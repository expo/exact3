//! Surface record ingress (`exactSurface`) and `postMessage` egress for hosted
//! worlds (LLP 1187.000 U3, A6; LLP 1183.011 B5, B6, B9).

#[cfg(exact_canvas_draw)]
use crate::Drawing;
use crate::{Answering, Interim};

impl<S: Answering> Interim<S> {
    /// Update or clear a named surface's plain JSON record in the runner.
    ///
    /// Returns `Ok(true)` if the runner accepted a new record and committed a
    /// state update, `Ok(false)` if unchanged or unread, and `Err(why)` on a
    /// refusal (leaving the runner's last accepted record intact per A6/B5).
    pub fn set_surface_record(&mut self, name: &str, json: Option<&str>) -> Result<bool, String> {
        let Some(runner) = self.runner.as_mut() else {
            return Err("session has no live runner; open a route first".into());
        };
        runner
            .set_surface_record(name, json)
            .map(|receipt| receipt.is_some())
            .map_err(|err| format!("{err:?}"))
    }

    /// Drain all queued `postMessage(text, surface)` commands emitted by accepted
    /// turns in emission order as `(surface, text)` pairs (preserving origin marks, A6).
    pub fn take_surface_posts(&mut self) -> Vec<(String, String)> {
        let Some(runner) = self.runner.as_mut() else {
            return Vec::new();
        };
        let commands = runner.take_commands();
        let mut posts = Vec::new();
        for cmd in commands {
            if cmd.name == "postMessage" && cmd.args.len() == 2 {
                if let (Some(text), Some(surface)) = (cmd.args[0].as_str(), cmd.args[1].as_str()) {
                    posts.push((surface.to_owned(), text.to_owned()));
                }
            }
        }
        posts
    }
}

#[cfg(exact_canvas_draw)]
impl<S: Answering> Drawing<S> {
    pub fn set_surface_record(&mut self, name: &str, json: Option<&str>) -> Result<bool, String> {
        self.core.set_surface_record(name, json)
    }

    pub fn take_surface_posts(&mut self) -> Vec<(String, String)> {
        self.core.take_surface_posts()
    }
}

#[cfg(test)]
mod tests {
    use crate::{Interim, Links};
    use exact_engine_api::{Answered, Engine, Event, Question, Verdict, Viewport};
    use exact_scene::Metrics;

    struct Fixed;
    impl exact_engine_api::Platform for Fixed {
        fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
            Metrics {
                width: text.len() as f32 * size * 0.5,
                height: size * 1.2,
                baseline: size,
            }
        }
    }

    const CONTRACT: &str = r#"
shape Hud
  coins: number

component Main
  resource hud = exactSurface("world") as shape Hud
  action buy()
    postMessage("buy 0", "world")
  view
    canvas surface=world()
      column
        text `${hud.coins}c` testId="coins"
        button press=buy() testId="buy"
          text "Buy"
"#;

    #[test]
    fn surface_record_updates_hud_refuses_bad_json_and_drains_post_message() {
        let plan = contract::compile(CONTRACT).unwrap().encode();
        let mut engine = Interim::from_plan(
            &plan,
            1,
            Box::new(Fixed),
            Viewport {
                width: 390.0,
                height: 844.0,
                font: 16.0,
            },
            Links::ALL,
        )
        .unwrap();
        engine.open("/").unwrap();
        let _ = engine.take_revision().unwrap();

        // Deliver a valid plain JSON record -> HUD updates from 0c to 42c.
        assert_eq!(
            engine
                .set_surface_record("world", Some(r#"{"coins":42}"#))
                .unwrap(),
            true
        );
        let Answered::Node(Some(coins_node)) = engine
            .sync(Question::Find {
                test_id: "coins".into(),
            })
            .unwrap()
        else {
            panic!("missing coins node");
        };
        let Answered::Texts(texts) = engine.sync(Question::Text { node: coins_node }).unwrap()
        else {
            panic!("missing coins text");
        };
        assert_eq!(texts, vec!["42c"]);

        // Malformed JSON record is refused and keeps last accepted 42c value (A6/B5).
        assert!(engine.set_surface_record("world", Some("{bad")).is_err());
        let Answered::Texts(kept) = engine.sync(Question::Text { node: coins_node }).unwrap()
        else {
            panic!("missing kept coins text");
        };
        assert_eq!(kept, vec!["42c"]);

        // Pressing Buy emits postMessage("buy 0", "world") drained via take_surface_posts (A6/B9).
        let Answered::Node(Some(buy_node)) = engine
            .sync(Question::Find {
                test_id: "buy".into(),
            })
            .unwrap()
        else {
            panic!("missing buy node");
        };
        assert_eq!(
            engine.post(Event::Press { node: buy_node }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(
            engine.take_surface_posts(),
            vec![("world".into(), "buy 0".into())]
        );
        assert!(engine.take_surface_posts().is_empty());
    }
}
