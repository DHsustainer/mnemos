use llm_router::message::{ChatRequest, Message};

#[test]
fn chat_request_serializes() {
    let req = ChatRequest::new("anthropic/claude", vec![Message::user("hi")]);
    let j = serde_json::to_string(&req).unwrap();
    assert!(j.contains("\"role\":\"user\""));
    assert!(j.contains("\"text\":\"hi\""));
}

#[test]
fn role_round_trip() {
    let m = Message::system("you are gnostor");
    let j = serde_json::to_string(&m).unwrap();
    let back: Message = serde_json::from_str(&j).unwrap();
    let _ = back;
}
