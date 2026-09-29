use crate::error::Result;
use crate::message::{ChatRequest, ChatResponse};
use async_trait::async_trait;
use futures::stream::BoxStream;

#[derive(Debug, Clone)]
pub enum StreamEvent {
    Text(String),
    ToolUseStart { id: String, name: String },
    ToolUseDelta { id: String, partial_input: String },
    ToolUseEnd { id: String },
    Done { stop_reason: Option<String> },
    Error(String),
}

pub type ChatStream<'a> = BoxStream<'a, Result<StreamEvent>>;

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse>;

    /// Streaming chat. Default implementation falls back to the non-streaming
    /// `chat` call and emits a single Text event + Done.
    async fn chat_stream<'a>(&'a self, req: ChatRequest) -> Result<ChatStream<'a>> {
        use crate::message::ContentBlock;
        use futures::stream;
        let resp = self.chat(req).await?;
        let mut events: Vec<Result<StreamEvent>> = Vec::new();
        for b in resp.content {
            match b {
                ContentBlock::Text { text } => events.push(Ok(StreamEvent::Text(text))),
                ContentBlock::ToolUse { id, name, input } => {
                    events.push(Ok(StreamEvent::ToolUseStart {
                        id: id.clone(),
                        name,
                    }));
                    events.push(Ok(StreamEvent::ToolUseDelta {
                        id: id.clone(),
                        partial_input: serde_json::to_string(&input).unwrap_or_default(),
                    }));
                    events.push(Ok(StreamEvent::ToolUseEnd { id }));
                }
                _ => {}
            }
        }
        events.push(Ok(StreamEvent::Done {
            stop_reason: resp.stop_reason,
        }));
        Ok(Box::pin(stream::iter(events)))
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Pide al motor que libere `model` de la memoria (RAM/VRAM) ya, sin esperar a que
    /// caduque. Solo tiene sentido en motores locales; en la nube no hay nada que liberar.
    async fn release(&self, _model: &str) -> Result<()> {
        Ok(())
    }
}
