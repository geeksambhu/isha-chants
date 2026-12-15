use anyhow::Result;
use isha_catalog::{Match, Track, resolve};
use isha_playback::{Playback, Status};
use serde_json::{Value, json};

fn empty() -> Value {
    json!({"version":"1.0","response":{}})
}
fn say(text: &str, ask: bool) -> Value {
    json!({"version":"1.0","response":{"outputSpeech":{"type":"PlainText","text":text},"shouldEndSession":!ask}})
}
fn directive(value: Value, session: bool) -> Value {
    let mut response = json!({"version":"1.0","response":{"directives":[value]}});
    if session {
        response["response"]["shouldEndSession"] = json!(true);
    }
    response
}
fn play(
    state: &Playback,
    token: &str,
    previous: Option<&str>,
    url: String,
    session: bool,
) -> Value {
    let mut stream = json!({"url":url,"token":token,"offsetInMilliseconds":if previous.is_some() {0} else {state.offset_ms}});
    if let Some(previous) = previous {
        stream["expectedPreviousToken"] = json!(previous);
    }
    directive(
        json!({"type":"AudioPlayer.Play","playBehavior":if previous.is_some(){"ENQUEUE"}else{"REPLACE_ALL"},"audioItem":{"stream":stream}}),
        session,
    )
}

/// Invoke inside Store::transition, after signature, allowlist and replay checks.
/// The URL factory must reject unavailable or unauthorized recordings.
pub fn dispatch(
    envelope: &Value,
    state: &mut Option<Playback>,
    tracks: &[Track],
    media_url: impl Fn(&str) -> Result<String>,
) -> Result<Value> {
    let request = &envelope["request"];
    let kind = request["type"].as_str().unwrap_or("");
    let token = request["token"].as_str().unwrap_or("");
    let offset = request["offsetInMilliseconds"].as_u64().unwrap_or(0);
    if kind.starts_with("AudioPlayer.") {
        let Some(p) = state.as_mut() else {
            return Ok(empty());
        };
        match kind {
            "AudioPlayer.PlaybackNearlyFinished" => {
                if let Some(next) = p.nearly_finished(token) {
                    return Ok(play(
                        p,
                        &next.token,
                        Some(&next.expected_previous_token),
                        media_url(&next.track)?,
                        false,
                    ));
                }
            }
            "AudioPlayer.PlaybackStarted" => p.started(token),
            "AudioPlayer.PlaybackFinished" => p.finished(token),
            "AudioPlayer.PlaybackStopped" => p.stopped_callback(token, offset),
            "AudioPlayer.PlaybackFailed" if p.current == token => {
                p.stop();
                p.status = Status::Failed;
            }
            _ => {}
        }
        return Ok(empty());
    }
    if kind == "SessionEndedRequest" {
        return Ok(empty());
    }
    let intent = match kind {
        "LaunchRequest" | "PlaybackController.PlayCommandIssued" => "AMAZON.ResumeIntent",
        "PlaybackController.PauseCommandIssued" => "AMAZON.PauseIntent",
        "PlaybackController.NextCommandIssued" => "AMAZON.NextIntent",
        "PlaybackController.PreviousCommandIssued" => "AMAZON.PreviousIntent",
        "IntentRequest" => request["intent"]["name"].as_str().unwrap_or(""),
        _ => return Ok(empty()),
    };
    let session = matches!(kind, "IntentRequest" | "LaunchRequest");
    match intent {
        "PlayChantIntent" | "PlayForCyclesIntent" | "PlayForDurationIntent" => {
            let slot = &request["intent"]["slots"]["chant"];
            let mut ids = Vec::new();
            if let Some(authorities) = slot
                .pointer("/resolutions/resolutionsPerAuthority")
                .and_then(Value::as_array)
            {
                for authority in authorities {
                    if authority.pointer("/status/code").and_then(Value::as_str)
                        == Some("ER_SUCCESS_MATCH")
                        && let Some(values) = authority["values"].as_array()
                    {
                        ids.extend(
                            values
                                .iter()
                                .filter_map(|v| v.pointer("/value/id").and_then(Value::as_str)),
                        );
                    }
                }
            }
            let id = match resolve(tracks, &ids, slot["value"].as_str().unwrap_or("")) {
                Match::Found(id) => id,
                Match::Ambiguous(_) => return Ok(say("Which version would you like?", true)),
                Match::Unknown => return Ok(say("Which chant would you like?", true)),
            };
            let requested_duration = if intent == "PlayForDurationIntent" {
                match request
                    .pointer("/intent/slots/duration/value")
                    .and_then(Value::as_str)
                    .and_then(crate::duration::milliseconds)
                {
                    Some(duration) => Some(duration),
                    None => return Ok(say("For how many minutes, up to twenty four hours?", true)),
                }
            } else {
                None
            };
            let cycles = if intent == "PlayForCyclesIntent" {
                let count = request
                    .pointer("/intent/slots/cycles/value")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<u32>().ok());
                match count {
                    Some(n) if n > 0 && n <= 10000 => Some(n),
                    _ => return Ok(say("How many repetitions?", true)),
                }
            } else if let Some(duration) = requested_duration {
                let Some(track_duration) = tracks
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.duration_ms)
                    .filter(|d| *d > 0)
                else {
                    return Ok(say(
                        "I do not have the duration of this recording yet.",
                        false,
                    ));
                };
                let repetitions = duration.div_ceil(track_duration);
                Some(u32::try_from(repetitions).map_err(anyhow::Error::msg)?)
            } else {
                None
            };
            let url = media_url(id)?;
            let mut p = Playback::start(id.into(), cycles).map_err(anyhow::Error::msg)?;
            p.requested_duration_ms = requested_duration;
            p.started_at = request["timestamp"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.timestamp());
            let mut response = play(&p, &p.current, None, url, session);
            if requested_duration.is_some() {
                response["response"]["outputSpeech"] = json!({"type":"PlainText","text":"I'll stop at the end of the repetition that reaches your requested time."});
            }
            *state = Some(p);
            Ok(response)
        }
        "PlayAllChantsIntent" | "ShuffleChantsIntent" => {
            let p = Playback::start_playlist(
                tracks.iter().map(|t| t.id.clone()).collect(),
                intent == "ShuffleChantsIntent",
            )
            .map_err(anyhow::Error::msg)?;
            let response = play(&p, &p.current, None, media_url(&p.track)?, session);
            *state = Some(p);
            Ok(response)
        }
        "AMAZON.NextIntent" | "AMAZON.PreviousIntent" | "AMAZON.RepeatIntent" => {
            let Some(p) = state.as_mut() else {
                return Ok(empty());
            };
            if intent == "AMAZON.RepeatIntent" {
                p.restart_current();
            } else {
                if p.playlist.is_empty() {
                    p.playlist = tracks.iter().map(|t| t.id.clone()).collect();
                    p.position = p.playlist.iter().position(|t| t == &p.track).unwrap_or(0);
                }
                p.skip(intent == "AMAZON.PreviousIntent");
            }
            Ok(play(p, &p.current, None, media_url(&p.track)?, session))
        }
        "LoopOnIntent" | "LoopOffIntent" => {
            if let Some(p) = state.as_mut() {
                p.remaining = if intent == "LoopOffIntent" {
                    Some(1)
                } else {
                    None
                };
                p.queued = None;
                p.queued_position = None;
                // Clear any already-enqueued repetition on the device too.
                return Ok(directive(
                    json!({"type":"AudioPlayer.ClearQueue","clearBehavior":"CLEAR_ENQUEUED"}),
                    session,
                ));
            }
            Ok(empty())
        }
        "AMAZON.ResumeIntent" => {
            let Some(p) = state.as_mut() else {
                return Ok(say("Which chant would you like?", true));
            };
            if !p.resume() {
                if p.status == Status::Playing {
                    return Ok(empty());
                }
                p.remaining = None;
                p.requested_duration_ms = None;
                p.restart_current();
            }
            Ok(play(p, &p.current, None, media_url(&p.track)?, session))
        }
        "AMAZON.PauseIntent" => {
            if let Some(p) = state.as_mut() {
                let context = &envelope["context"]["AudioPlayer"];
                if context["token"].as_str() == Some(p.current.as_str()) {
                    p.pause(
                        context["offsetInMilliseconds"]
                            .as_u64()
                            .unwrap_or(p.offset_ms),
                    );
                } else {
                    p.pause(p.offset_ms);
                }
            }
            Ok(directive(json!({"type":"AudioPlayer.Stop"}), session))
        }
        "AMAZON.StopIntent" | "AMAZON.CancelIntent" => {
            if let Some(p) = state.as_mut() {
                p.stop();
            }
            Ok(directive(
                json!({"type":"AudioPlayer.ClearQueue","clearBehavior":"CLEAR_ALL"}),
                session,
            ))
        }
        "NowPlayingIntent" => Ok(say(
            state
                .as_ref()
                .and_then(|p| tracks.iter().find(|t| t.id == p.track))
                .map(|t| t.title.as_str())
                .unwrap_or("Nothing is selected."),
            false,
        )),
        "ListChantsIntent" => Ok(say(
            &tracks
                .iter()
                .map(|t| format!("{} {}", t.title, t.version))
                .collect::<Vec<_>>()
                .join(", "),
            false,
        )),
        "AMAZON.HelpIntent" => Ok(say(
            "Ask me to play a chant, or play a chant twenty one times.",
            true,
        )),
        _ if !session => Ok(empty()),
        _ => Ok(say("Which chant would you like?", true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enqueue_is_silent_and_guarded() -> Result<()> {
        let mut state = Some(Playback::start("track".into(), None).unwrap());
        let token = state.as_ref().unwrap().current.clone();
        let request =
            json!({"request":{"type":"AudioPlayer.PlaybackNearlyFinished","token":token}});
        let response = dispatch(&request, &mut state, &[], |_| {
            Ok("https://example.com/audio".into())
        })?;
        assert_eq!(
            response.pointer("/response/directives/0/playBehavior"),
            Some(&json!("ENQUEUE"))
        );
        assert_eq!(
            response.pointer("/response/directives/0/audioItem/stream/expectedPreviousToken"),
            Some(&json!(token))
        );
        assert!(response.pointer("/response/outputSpeech").is_none());
        assert_eq!(
            dispatch(&request, &mut state, &[], |_| unreachable!())?,
            empty()
        );
        state.as_mut().unwrap().stop();
        assert_eq!(
            dispatch(&request, &mut state, &[], |_| unreachable!())?,
            empty()
        );
        Ok(())
    }
}
