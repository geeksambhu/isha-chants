//! Deterministic per-device playback transitions. Persist transitions atomically
//! before responding to Alexa. Tokens remain opaque across generations.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Playing,
    Paused,
    Stopped,
    Finished,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playback {
    pub track: String,
    pub generation: String,
    pub current: String,
    pub queued: Option<String>,
    pub offset_ms: u64,
    /// Includes the current repetition. None means indefinite repeat.
    pub remaining: Option<u32>,
    pub status: Status,
    #[serde(default)]
    pub playlist: Vec<String>,
    #[serde(default)]
    pub position: usize,
    #[serde(default)]
    pub queued_position: Option<usize>,
    #[serde(default)]
    pub requested_duration_ms: Option<u64>,
    #[serde(default)]
    pub started_at: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Enqueue {
    pub token: String,
    pub expected_previous_token: String,
    pub track: String,
}

impl Playback {
    pub fn start(track: String, cycles: Option<u32>) -> Result<Self, &'static str> {
        if cycles == Some(0) || track.is_empty() {
            return Err("track and positive cycle count required");
        }
        Ok(Self {
            track,
            generation: Uuid::new_v4().to_string(),
            current: Uuid::new_v4().to_string(),
            queued: None,
            offset_ms: 0,
            remaining: cycles,
            status: Status::Playing,
            playlist: vec![],
            position: 0,
            queued_position: None,
            requested_duration_ms: None,
            started_at: None,
        })
    }

    pub fn start_playlist(mut tracks: Vec<String>, shuffle: bool) -> Result<Self, &'static str> {
        if tracks.is_empty() {
            return Err("empty playlist");
        }
        if shuffle {
            // Random UUID keys produce a shuffled cycle without introducing a
            // separate random generator. The order persists across restarts.
            tracks.sort_by_cached_key(|_| Uuid::new_v4());
        }
        let mut state = Self::start(tracks[0].clone(), None)?;
        state.playlist = tracks;
        Ok(state)
    }

    pub fn skip(&mut self, previous: bool) {
        if !self.playlist.is_empty() {
            let length = self.playlist.len();
            self.position = if previous {
                (self.position + length - 1) % length
            } else {
                (self.position + 1) % length
            };
            self.track = self.playlist[self.position].clone();
        }
        self.restart_current();
    }

    pub fn restart_current(&mut self) {
        self.generation = Uuid::new_v4().to_string();
        self.current = Uuid::new_v4().to_string();
        self.queued = None;
        self.queued_position = None;
        self.offset_ms = 0;
        self.status = Status::Playing;
    }

    pub fn nearly_finished(&mut self, token: &str) -> Option<Enqueue> {
        if self.status != Status::Playing
            || self.current != token
            || self.queued.is_some()
            || self.remaining == Some(1)
        {
            return None;
        }
        let next = Uuid::new_v4().to_string();
        self.queued = Some(next.clone());
        let track = if self.playlist.is_empty() {
            self.track.clone()
        } else {
            let position = (self.position + 1) % self.playlist.len();
            self.queued_position = Some(position);
            self.playlist[position].clone()
        };
        Some(Enqueue {
            token: next,
            track,
            expected_previous_token: self.current.clone(),
        })
    }

    pub fn started(&mut self, token: &str) {
        if self.status != Status::Playing || self.queued.as_deref() != Some(token) {
            return;
        }
        self.current = token.to_owned();
        if let Some(position) = self.queued_position.take() {
            self.position = position;
            self.track = self.playlist[position].clone();
        }
        self.queued = None;
        self.queued_position = None;
        self.offset_ms = 0;
        self.remaining = self.remaining.map(|n| n.saturating_sub(1));
    }

    pub fn finished(&mut self, token: &str) {
        if self.status == Status::Playing && self.current == token && self.queued.is_none() {
            self.status = Status::Finished;
            self.offset_ms = 0;
        }
    }

    pub fn pause(&mut self, offset_ms: u64) {
        if self.status == Status::Playing {
            self.status = Status::Paused;
            self.offset_ms = offset_ms;
            self.queued = None;
            self.queued_position = None;
        }
    }

    pub fn stopped_callback(&mut self, token: &str, offset_ms: u64) {
        if self.current == token && self.status == Status::Paused {
            self.offset_ms = offset_ms;
        }
    }

    pub fn resume(&mut self) -> bool {
        if self.status != Status::Paused {
            return false;
        }
        self.current = Uuid::new_v4().to_string();
        self.queued = None;
        self.queued_position = None;
        self.status = Status::Playing;
        true
    }

    pub fn stop(&mut self) {
        self.status = Status::Stopped;
        self.queued = None;
        self.queued_position = None;
        self.offset_ms = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousand_repetitions_and_duplicate_callbacks() {
        let mut p = Playback::start("shambho".into(), None).unwrap();
        for _ in 0..1000 {
            let old = p.current.clone();
            let q = p.nearly_finished(&old).unwrap();
            assert_eq!(q.expected_previous_token, old);
            assert!(p.nearly_finished(&old).is_none());
            p.started(&q.token);
            p.started(&q.token);
            p.finished(&old);
            assert_eq!(p.status, Status::Playing);
            assert!(p.nearly_finished(&old).is_none());
            assert_eq!(p.remaining, None);
        }
    }

    #[test]
    fn exactly_twenty_one_cycles() {
        let mut p = Playback::start("shambho".into(), Some(21)).unwrap();
        for remaining in (2..=21).rev() {
            assert_eq!(p.remaining, Some(remaining));
            let q = p.nearly_finished(&p.current.clone()).unwrap();
            p.started(&q.token);
            p.started(&q.token);
        }
        assert_eq!(p.remaining, Some(1));
        assert!(p.nearly_finished(&p.current.clone()).is_none());
        p.finished(&p.current.clone());
        assert_eq!(p.status, Status::Finished);
    }

    #[test]
    fn pause_resume_and_stale_stop() {
        let mut p = Playback::start("shambho".into(), None).unwrap();
        let old = p.current.clone();
        p.pause(123);
        p.stopped_callback(&old, 456);
        assert!(p.resume());
        p.stopped_callback(&old, 999);
        assert_eq!(p.offset_ms, 456);
        assert!(p.nearly_finished(&old).is_none());
        p.stop();
        assert!(p.nearly_finished(&p.current.clone()).is_none());
        assert!(!p.resume());
    }

    #[test]
    fn independent_devices_and_switches() {
        let mut first = Playback::start("shambho".into(), None).unwrap();
        let mut second = Playback::start("nirvana".into(), None).unwrap();
        assert!(second.nearly_finished(&first.current).is_none());
        let old = first.current;
        first = Playback::start("nirvana".into(), None).unwrap();
        assert!(first.nearly_finished(&old).is_none());
    }
}

pub mod store;

#[cfg(test)]
mod playlist_tests {
    use super::*;
    #[test]
    fn sequential_tokens_and_out_of_order_finish() {
        let mut p = Playback::start_playlist(vec!["a".into(), "b".into()], false).unwrap();
        let old = p.current.clone();
        let next = p.nearly_finished(&old).unwrap();
        assert_eq!(next.track, "b");
        assert_eq!(p.track, "a");
        p.started(&next.token);
        p.finished(&old);
        assert_eq!(p.track, "b");
        assert_eq!(p.status, Status::Playing);
        p.skip(true);
        assert_eq!(p.track, "a");
        assert!(p.nearly_finished(&next.token).is_none());
    }
    #[test]
    fn shuffle_preserves_each_track_and_persists_order() {
        let p = Playback::start_playlist(vec!["a".into(), "b".into(), "c".into()], true).unwrap();
        let saved = serde_json::to_string(&p).unwrap();
        let restored: Playback = serde_json::from_str(&saved).unwrap();
        assert_eq!(p.playlist, restored.playlist);
        let mut tracks = p.playlist;
        tracks.sort();
        assert_eq!(tracks, ["a", "b", "c"]);
    }
}
