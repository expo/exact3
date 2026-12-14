//! Check AHAP structure at build time. Core Haptics applies the device's parameter
//! defaults and clamping to the original bytes at playback.
use serde::Deserialize;

#[derive(Debug, Default)]
pub(super) struct Validation {
    pub(super) audio: bool,
    pub(super) waveforms: Vec<String>,
}

// Serde also accepts positional arrays for ordinary structs. AHAP requires dictionaries.
// The wrapper sees any keys left over after flattening the payload.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dictionary<T> {
    #[serde(flatten)]
    data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Ahap {
    version: f64,
    pattern: Vec<Entry>,
    #[serde(default, rename = "Metadata")]
    _metadata: serde::de::IgnoredAny,
}

#[derive(Deserialize)]
#[serde(rename_all_fields = "PascalCase", deny_unknown_fields)]
enum Entry {
    Event(Dictionary<Event>),
    Parameter {
        #[serde(flatten)]
        control: Control,
        parameter_value: f32,
    },
    ParameterCurve {
        #[serde(flatten)]
        control: Control,
        #[serde(rename = "ParameterCurveControlPoints")]
        points: Vec<Dictionary<Point>>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Event {
    event_type: String,
    time: f64,
    #[serde(default)]
    event_duration: f64,
    #[serde(default)]
    event_parameters: Vec<Dictionary<EventParameter>>,
    #[serde(default, deserialize_with = "present")]
    event_waveform_path: Option<String>,
    #[serde(default, deserialize_with = "present")]
    event_waveform_loop_enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    event_waveform_use_volume_envelope: Option<bool>,
}

// AHAP permits omission, but an explicit null is not a waveform value.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct EventParameter {
    #[serde(rename = "ParameterID")]
    id: String,
    #[serde(rename = "ParameterValue")]
    value: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Point {
    time: f64,
    parameter_value: f32,
}

#[derive(Deserialize)]
struct Control {
    #[serde(rename = "Time")]
    time: f64,
    #[serde(rename = "ParameterID")]
    id: String,
}

// Foundation permits trailing commas in AHAP. Keep offsets and the bundled bytes
// intact, including comma/bracket pairs inside waveform paths.
fn json_for_validation(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let mut json = std::borrow::Cow::Borrowed(bytes);
    let mut quoted = false;
    let mut escaped = false;
    let mut previous = 0;
    for (i, &byte) in bytes.iter().enumerate() {
        if quoted {
            if !escaped && byte == b'"' {
                quoted = false;
            }
            escaped = !escaped && byte == b'\\';
        } else if byte == b'"' {
            quoted = true;
        } else if byte == b',' && !matches!(previous, b'[' | b'{' | b',') {
            let next = bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
            if matches!(next, Some(b']' | b'}')) {
                json.to_mut()[i] = b' ';
            }
        }
        if !byte.is_ascii_whitespace() {
            previous = byte;
        }
    }
    json
}

pub(super) fn validate(bytes: &[u8]) -> Result<Validation, String> {
    let Dictionary { data: ahap }: Dictionary<Ahap> =
        serde_json::from_slice(&json_for_validation(bytes))
            .map_err(|e| format!("invalid AHAP JSON: {e}"))?;
    if ahap.version != 1.0 {
        return Err("use AHAP Version 1.0".into());
    }
    if !ahap
        .pattern
        .iter()
        .any(|entry| matches!(entry, Entry::Event(_)))
    {
        return Err("add at least one Event to Pattern".into());
    }
    let mut result = Validation::default();
    for (i, entry) in ahap.pattern.into_iter().enumerate() {
        let check = match entry {
            Entry::Event(event) => event.data.validate(&mut result),
            Entry::Parameter {
                control,
                parameter_value,
            } => control.validate(0.0, parameter_value),
            Entry::ParameterCurve { control, points } => {
                if points.is_empty()
                    || points
                        .windows(2)
                        .any(|pair| pair[0].data.time > pair[1].data.time)
                {
                    Err("supply ParameterCurveControlPoints in increasing Time order".into())
                } else {
                    points
                        .into_iter()
                        .try_for_each(|p| control.validate(p.data.time, p.data.parameter_value))
                }
            }
        };
        check.map_err(|error| format!("Pattern[{i}]: {error}"))?;
    }
    Ok(result)
}

// Core Haptics can round AHAP times to Float. Check signs before rounding
// and the scheduled time after rounding both operands.
fn valid_timing(start: f64, offset: f64) -> bool {
    start >= 0.0 && offset >= 0.0 && (start as f32 + offset as f32).is_finite()
}

impl Control {
    fn validate(&self, relative_time: f64, value: f32) -> Result<(), String> {
        if !matches!(
            self.id.as_str(),
            "HapticIntensityControl"
                | "HapticSharpnessControl"
                | "HapticAttackTimeControl"
                | "HapticDecayTimeControl"
                | "HapticReleaseTimeControl"
                | "AudioVolumeControl"
                | "AudioPanControl"
                | "AudioPitchControl"
                | "AudioBrightnessControl"
                | "AudioAttackTimeControl"
                | "AudioDecayTimeControl"
                | "AudioReleaseTimeControl"
        ) {
            return Err(format!("unknown dynamic ParameterID {:?}", self.id));
        }
        if !valid_timing(self.time, relative_time) {
            return Err(format!("{} needs finite, nonnegative Time", self.id));
        }
        if !value.is_finite() {
            return Err(format!("{} needs a finite ParameterValue", self.id));
        }
        Ok(())
    }
}

impl Event {
    fn validate(self, result: &mut Validation) -> Result<(), String> {
        let kind = self.event_type.as_str();
        let duration = self.event_duration;
        if !valid_timing(self.time, duration) {
            return Err("use finite, nonnegative Time and EventDuration in seconds".into());
        }
        let has_duration = duration as f32 > 0.0;
        let audio = match kind {
            "HapticContinuous" if !has_duration || duration > 30.0 => {
                return Err(
                    "set HapticContinuous EventDuration above 0 and at most 30 seconds".into(),
                );
            }
            "AudioContinuous" if !has_duration => {
                return Err("set a positive AudioContinuous EventDuration".into());
            }
            "HapticTransient" | "HapticContinuous" => false,
            "AudioContinuous" | "AudioCustom" => true,
            _ => return Err(format!("unknown EventType {kind:?}, use HapticTransient, HapticContinuous, AudioContinuous or AudioCustom")),
        };
        if kind == "AudioCustom" {
            let path = self
                .event_waveform_path
                .filter(|s| !s.trim().is_empty())
                .ok_or("set EventWaveformPath for AudioCustom")?;
            if self.event_waveform_loop_enabled == Some(true) && !has_duration {
                return Err("set a positive EventDuration for looping AudioCustom".into());
            }
            result.waveforms.push(path);
        } else if self.event_waveform_path.is_some()
            || self.event_waveform_loop_enabled.is_some()
            || self.event_waveform_use_volume_envelope.is_some()
        {
            return Err("use EventWaveform fields only with AudioCustom".into());
        }
        for parameter in self.event_parameters {
            let EventParameter { id, value } = parameter.data;
            if id == "Sustained" && value.is_boolean() {
                continue;
            }
            let value = value
                .as_f64()
                .ok_or_else(|| format!("{id} needs a numeric ParameterValue"))?;
            let valid = match id.as_str() {
                "HapticIntensity" | "HapticSharpness" => !audio,
                "AudioVolume" | "AudioPan" | "AudioPitch" | "AudioBrightness" => audio,
                "AttackTime" | "DecayTime" | "ReleaseTime" => true,
                "Sustained" if value != 0.0 && value != 1.0 => {
                    return Err("set Sustained to 0 or 1".into());
                }
                "Sustained" => true,
                _ => false,
            };
            if !valid || !(value as f32).is_finite() {
                return Err(format!("invalid {kind} event parameter {id} = {value}"));
            }
        }
        result.audio |= audio;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ahap_overlapping_events_and_automation() {
        let pattern = json!({"Version": 1.0, "Metadata": {}, "Pattern": [
            {"Event": {"EventType":"HapticTransient", "Time": 0.3}},
            {"Event": {"EventType":"HapticContinuous", "Time": 0, "EventDuration": 30,
                "EventParameters":[{"ParameterID":"HapticSharpness","ParameterValue":0.6}]}},
            {"Parameter":{"Time":0.1, "ParameterID":"HapticSharpnessControl", "ParameterValue":-0.2}},
            {"ParameterCurve":{"Time":0.2, "ParameterID":"HapticIntensityControl",
                "ParameterCurveControlPoints":[{"Time":0,"ParameterValue":1},{"Time":1,"ParameterValue":0}]}}
        ]});
        let check = |p: &serde_json::Value| validate(p.to_string().as_bytes()).unwrap();
        assert!(!check(&pattern).audio);
        let mut mixed = pattern;
        mixed["Pattern"][0] =
            json!({"Event":{"EventType":"AudioContinuous","Time":0,"EventDuration":0.2}});
        assert!(check(&mixed).audio);
        mixed["Pattern"][0] = json!({"Event":{"EventType":"AudioCustom","Time":0,
            "EventWaveformPath":"audio/chime.wav","EventWaveformUseVolumeEnvelope":false,
            "EventWaveformLoopEnabled":false,"EventParameters":[{"ParameterID":"AudioPan","ParameterValue":-1}]}});
        let result = check(&mixed);
        assert!(result.audio);
        assert_eq!(result.waveforms, ["audio/chime.wav"]);
    }

    #[test]
    fn apple_ahap_trailing_commas_and_sustained_values() {
        let pattern = r#"{"Version":1, "Pattern":[
          {"Event":{"Time":0,"EventType":"AudioCustom","EventWaveformPath":"haptics/,].wav",
            "EventParameters":[{"ParameterID":"Sustained","ParameterValue":false,}],}},
        ]}"#;
        let result = validate(pattern.as_bytes()).unwrap();
        assert_eq!(result.waveforms, ["haptics/,].wav"]);
        for value in ["true", "0", "1"] {
            validate(pattern.replace("false", value).as_bytes()).unwrap();
        }
        for value in ["0.99999999", "1e-60", "-1e-60"] {
            let error = validate(pattern.replace("false", value).as_bytes()).unwrap_err();
            assert!(error.contains("Sustained"), "{error}");
        }
        assert!(validate(pattern.replace("Sustained", "AudioPan").as_bytes()).is_err());
        assert!(validate(pattern.replace("false,", "false,,").as_bytes()).is_err());
    }

    #[test]
    fn ahap_optional_event_fields_reject_null() {
        for field in [
            "EventDuration",
            "EventWaveformPath",
            "EventWaveformLoopEnabled",
            "EventWaveformUseVolumeEnvelope",
        ] {
            let pattern = json!({"Version":1,"Pattern":[{"Event":{
                "Time":0,"EventType":"HapticTransient",field:null}}]});
            assert!(validate(pattern.to_string().as_bytes()).is_err(), "{field}");
        }
    }

    #[test]
    fn ahap_checks_timing_at_input_and_playback_precision() {
        let curve = |time: f64, offset: f64| {
            json!({"ParameterCurve":{"Time":time,"ParameterID":"HapticIntensityControl",
                "ParameterCurveControlPoints":[{"Time":offset,"ParameterValue":1}]}})
        };
        for entry in [
            json!({"Event":{"Time":-1e-50,"EventType":"HapticTransient"}}),
            json!({"Event":{"Time":1e39,"EventType":"HapticTransient"}}),
            json!({"Event":{"Time":0,"EventType":"HapticContinuous","EventDuration":30.0000001}}),
            json!({"Event":{"Time":0,"EventType":"HapticContinuous","EventDuration":1e-50}}),
            json!({"Event":{"Time":0,"EventType":"AudioContinuous","EventDuration":1e-50}}),
            json!({"Event":{"Time":0,"EventType":"AudioCustom","EventDuration":1e-50,
                "EventWaveformPath":"loop.wav","EventWaveformLoopEnabled":true}}),
            json!({"Event":{"Time":0,"EventType":"AudioContinuous","EventDuration":1e39}}),
            json!({"Event":{"Time":2e38,"EventType":"AudioContinuous","EventDuration":2e38}}),
            json!({"Parameter":{"Time":1e39,"ParameterID":"HapticIntensityControl","ParameterValue":1}}),
            curve(1e39, 0.0),
            curve(0.0, 1e39),
            curve(2e38, 2e38),
        ] {
            let pattern = json!({"Version":1,"Pattern":[{"Event":{"Time":0,"EventType":"HapticTransient"}},entry]});
            assert!(
                validate(pattern.to_string().as_bytes()).is_err(),
                "accepted {entry}"
            );
        }
    }

    #[test]
    fn seeded_ahap_invalid_patterns() {
        for (entry, field) in [
            (json!({"Event":{"Time":0,"EventType":"Tap"}}), "Tap"),
            (
                json!({"Event":{"Time":0,"EventType":"HapticTransient","EventParameter":[]}}),
                "EventParameter",
            ),
            (
                json!({"ParameterCurve":{"Time":0,"ParameterID":"AudioVolumeControl",
                "ParameterCurveControlPoints":[{"Time":0,"ParameterValue":0,"Bogus":1}]}}),
                "Bogus",
            ),
            (
                json!({"Event":{"Time":-1,"EventType":"HapticTransient"}}),
                "Time",
            ),
            (
                json!({"Event":{"Time":0,"EventType":"HapticContinuous","EventDuration":31}}),
                "EventDuration",
            ),
            (
                json!({"Event":{"Time":0,"EventType":"AudioContinuous"}}),
                "EventDuration",
            ),
            (
                json!({"Event":{"Time":0,"EventType":"AudioCustom"}}),
                "EventWaveformPath",
            ),
            (
                json!({"Event":{"Time":0,"EventType":"AudioCustom","EventWaveformPath":"loop.wav",
                    "EventWaveformLoopEnabled":true}}),
                "EventDuration",
            ),
            (
                json!({"Event":{"Time":0,"EventType":"HapticContinuous","EventDuration":1,
                    "EventParameters":[{"ParameterID":"Sustained","ParameterValue":0.5}]}}),
                "Sustained",
            ),
            (
                json!({"Event":{"Time":0,"EventType":"HapticTransient","EventParameters":[
                {"ParameterID":"AudioVolume","ParameterValue":1}]}}),
                "AudioVolume",
            ),
            (
                json!({"Parameter":{"Time":0,"ParameterID":"HapticIntensity","ParameterValue":1}}),
                "HapticIntensity",
            ),
            (
                json!({"ParameterCurve":{"Time":0,"ParameterID":"AudioVolumeControl",
                "ParameterCurveControlPoints":[{"Time":1,"ParameterValue":0},{"Time":0,"ParameterValue":1}]}}),
                "Time",
            ),
        ] {
            let p = json!({"Version":1,"Pattern":[{"Event":{"Time":0,"EventType":"HapticTransient"}},entry]});
            let error = validate(p.to_string().as_bytes()).unwrap_err();
            assert!(error.contains(field), "{field} missing from {error}");
        }
        for bad in [
            "{",
            r#"{"Version":1,"Pattern":[]}"#,
            r#"{"Version":2,"Pattern":[{"Event":{"Time":0,"EventType":"HapticTransient"}}]}"#,
            r#"[1,[{"Event":{"Time":0,"EventType":"HapticTransient"}}]]"#,
            r#"{"Version":1,"Pattern":[{"Event":["HapticTransient",0,null,[],null,null,null]}]}"#,
            r#"{"Version":1,"Pattern":[{"Event":{"Time":0,"EventType":"AudioCustom","EventWaveformPath":"a","EventWaveformPath":"b"}}]}"#,
        ] {
            assert!(validate(bad.as_bytes()).is_err(), "accepted {bad}");
        }
    }
}
