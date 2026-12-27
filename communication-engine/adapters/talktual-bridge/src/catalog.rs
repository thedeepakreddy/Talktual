//! What the engine has to offer (`catalog`), and the Phase 10 corrections:
//! facade calls of Phases 2, 5, 6, 9 and 10 the bridge did not reach.

use serde_json::json;

use crate::protocol::{ClientMsg, ServerMsg};
use crate::{Bridge, Session, error, phases6_9, to_json};

impl Bridge {
    /// Devices and adapters. Listing them loads and opens nothing.
    pub(crate) async fn catalog(&self) -> Vec<ServerMsg> {
        let e = &self.engine;
        let phrases: Vec<serde_json::Value> = phases6_9::phrases()
            .unwrap_or_default()
            .iter()
            .map(|p| {
                json!({
                    "source": p.source_language,
                    "target": p.target_language,
                    "text": p.source,
                })
            })
            .collect();
        vec![ServerMsg::Catalog {
            devices: to_json(&e.audio_devices().await.ok()),
            semantics: to_json(&e.semantic_adapters().await.unwrap_or_default()),
            translators: to_json(&e.translation_adapters().await.unwrap_or_default()),
            synthesizers: to_json(&e.synthesizers().await.unwrap_or_default()),
            phrases: phrases.into(),
        }]
    }

    /// Phase 10: correct the conversation, or start it afresh. The result
    /// arrives as conversation events.
    pub(crate) async fn conversation(&self, s: &Session, msg: ClientMsg) -> Vec<ServerMsg> {
        let (Some(id), Some(_), true) = (s.session, s.stream, s.conversation) else {
            return vec![error(
                "bridge.no_conversation",
                "the conversation is not running",
                false,
            )];
        };
        let done = match msg {
            ClientMsg::ConversationCorrect { correction } => {
                self.engine.correct_conversation(id, correction).await
            }
            _ => self.engine.reset_conversation(id).await,
        };
        match done {
            Ok(_) => Vec::new(),
            Err(e) => vec![error(e.code(), &e.to_string(), false)],
        }
    }
}
