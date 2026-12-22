use super::*;

fn completion(content: &str) -> Value {
    json!({
        "choices": [{
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": content, "refusal": null }
        }]
    })
}

fn answer(content: &str) -> Result<EvaluationAnswer> {
    parse_answer(&serde_json::to_vec(&completion(content))?)
}

#[test]
fn binary_presets_and_type_checks() {
    let goal = Preset::GoalMatch.question();
    let watermark = Preset::NoWatermark.question();
    let yes = answer(r#"{"answer":true}"#).unwrap();
    let no = answer(r#"{"answer":false}"#).unwrap();
    assert!(goal.accepts(&yes).unwrap());
    assert!(!goal.accepts(&no).unwrap());
    assert!(!watermark.accepts(&yes).unwrap());
    assert!(watermark.accepts(&no).unwrap());
    assert!(
        goal.accepts(&answer(r#"{"answer":"true"}"#).unwrap())
            .is_err()
    );
}

#[test]
fn choice_and_score_validate_against_criteria() {
    let choice: Question = serde_json::from_value(json!({
        "type": "choice", "instructions": "Choose the subject",
        "criteria": { "bird": "a bird is visible", "other": "no bird is visible" },
        "accept": ["bird"]
    }))
    .unwrap();
    choice.validate().unwrap();
    assert!(
        choice
            .accepts(&answer(r#"{"answer":"bird"}"#).unwrap())
            .unwrap()
    );
    assert!(
        !choice
            .accepts(&answer(r#"{"answer":"other"}"#).unwrap())
            .unwrap()
    );
    assert!(
        choice
            .accepts(&answer(r#"{"answer":"Bird"}"#).unwrap())
            .is_err()
    );

    let score: Question = serde_json::from_value(json!({
        "type": "score", "instructions": "Score example quality",
        "criteria": ["poor", "usable", "excellent"], "min_score": 2
    }))
    .unwrap();
    score.validate().unwrap();
    assert!(!score.accepts(&answer(r#"{"answer":1}"#).unwrap()).unwrap());
    assert!(score.accepts(&answer(r#"{"answer":2}"#).unwrap()).unwrap());
    for invalid in [r#"{"answer":0}"#, r#"{"answer":4}"#, r#"{"answer":"2"}"#] {
        assert!(
            score.accepts(&answer(invalid).unwrap()).is_err(),
            "{invalid}"
        );
    }
    assert!(answer(r#"{"answer":2.0}"#).is_err());
}

#[test]
fn configuration_defaults_and_validation() {
    let config: EvaluationConfig = serde_json::from_value(json!({})).unwrap();
    assert_eq!(config.provider.key_variable(), "OPENROUTER_API_KEY");
    assert!(config.question.is_none());
    assert!(serde_json::from_value::<EvaluationConfig>(json!({"api_key": "no"})).is_err());
    let config: EvaluationConfig = toml::from_str(
        r#"
provider = "openai"
[question]
type = "binary"
instructions = "Are there cats?"
[question.criteria]
true = "Visible cats."
false = "No visible cats."
"#,
    )
    .unwrap();
    assert_eq!(config.provider.key_variable(), "OPENAI_API_KEY");
    let binary = config.question.unwrap();
    binary.validate().unwrap();
    assert!(binary.accepts(&EvaluationAnswer::Binary(true)).unwrap());

    let invalid = Question::Score {
        instructions: "Score quality".into(),
        criteria: vec!["bad".into(), "good".into()],
        min_score: 3,
    };
    assert!(invalid.validate().is_err());
}

#[test]
fn malformed_and_incomplete_responses_are_failures() {
    for invalid in [
        "",
        "true",
        "[true]",
        r#"{"answer":true} extra"#,
        "```json\n{\"answer\":true}\n```",
        r#"{"answer":true,"answer":false}"#,
        r#"{"answer":true,"accepted":true}"#,
        r#"{"answer":null}"#,
        r#"{"answer":[true]}"#,
    ] {
        assert!(answer(invalid).is_err(), "{invalid}");
    }
    for (field, value) in [
        ("/choices/0/finish_reason", json!("length")),
        ("/choices/0/message/refusal", json!("refused")),
        ("/choices/0/message/content", Value::Null),
        ("/choices/0/message/role", json!("tool")),
        ("/choices", json!([])),
    ] {
        let mut invalid = completion(r#"{"answer":true}"#);
        *invalid.pointer_mut(field).unwrap() = value;
        assert!(parse_answer(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }
    let mut invalid = completion(r#"{"answer":true}"#);
    invalid["error"] = json!({"message":"provider error"});
    assert!(parse_answer(&serde_json::to_vec(&invalid).unwrap()).is_err());
}

#[test]
fn multimodal_requests_include_goal_state_and_image() {
    let prompt = Preset::GoalMatch.question().prompt(
        "Birds",
        &BTreeMap::from([("habitat".into(), "forest".into())]),
    );
    assert!(prompt.contains(r#""goal":"Birds""#));
    assert!(prompt.contains(r#""habitat":"forest""#));
    for provider in [Provider::OpenAi, Provider::OpenRouter] {
        let model = provider.default_model();
        let body = request(provider, model, &prompt, &[1, 2, 3], "image/png").unwrap();
        assert_eq!(body["model"], model);
        assert_eq!(body["response_format"]["type"], "json_object");
        let content = &body["messages"][1]["content"];
        assert_eq!(content[0]["text"], prompt.as_str());
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,AQID");
    }
    assert!(request(Provider::OpenAi, "model", "prompt", &[0], "image/svg+xml").is_err());
    assert!(request(Provider::OpenAi, "model", "prompt", &[], "image/png").is_err());
}
