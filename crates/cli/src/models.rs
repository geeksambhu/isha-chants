use anyhow::{Result, ensure};
use isha_catalog::Track;
use serde_json::{Value, json};
use std::path::Path;

pub fn generate(tracks: &[Track], output: &Path, invocation: &str) -> Result<()> {
    ensure!(
        !tracks.is_empty(),
        "discover or import recordings before generating models"
    );
    let values: Vec<Value> = tracks
        .iter()
        .map(|track| {
            let name = format!("{} {}", track.title, track.version)
                .trim()
                .to_owned();
            json!({"id":track.id,"name":{"value":name,"synonyms":track.aliases}})
        })
        .collect();
    let mut intents: Vec<Value> = [
        "Pause", "Resume", "Stop", "Cancel", "Next", "Previous", "Repeat", "Help", "Fallback",
    ]
    .iter()
    .map(|name| json!({"name":format!("AMAZON.{name}Intent")}))
    .collect();
    intents.push(json!({"name":"PlayChantIntent","slots":[{"name":"chant","type":"CHANT_NAME"}],"samples":["play {chant}","start {chant}","{chant}"]}));
    intents.push(json!({"name":"PlayForCyclesIntent","slots":[{"name":"chant","type":"CHANT_NAME"},{"name":"cycles","type":"AMAZON.NUMBER"}],"samples":["play {chant} {cycles} times","repeat {chant} {cycles} times"]}));
    intents.push(json!({"name":"PlayForDurationIntent","slots":[{"name":"chant","type":"CHANT_NAME"},{"name":"duration","type":"AMAZON.DURATION"}],"samples":["play {chant} for {duration}"]}));
    for (name, samples) in [
        ("PlayAllChantsIntent", vec!["play all chants"]),
        (
            "ListChantsIntent",
            vec!["list chants", "what chants are available"],
        ),
        (
            "NowPlayingIntent",
            vec!["what is playing", "what chant is this"],
        ),
        ("ShuffleChantsIntent", vec!["shuffle chants"]),
        ("LoopOnIntent", vec!["loop on", "repeat continuously"]),
        ("LoopOffIntent", vec!["loop off", "play once"]),
    ] {
        intents.push(json!({"name":name,"samples":samples}));
    }
    let model = json!({"interactionModel":{"languageModel":{"invocationName":invocation,"intents":intents,"types":[{"name":"CHANT_NAME","values":values}]}}});
    std::fs::create_dir_all(output)?;
    for locale in ["en-US", "en-IN"] {
        super::write_json(&output.join(format!("{locale}.json")), &model)?;
    }
    Ok(())
}
