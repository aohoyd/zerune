use crate::plan_wire;
use serde_json::{Value, json};
use zerune_proto::{HarnessId, UserInputAnswer, UserInputQuestion};

pub(super) enum Input {
    Plan,
    CodexQuestions(Vec<(String, String)>),
    Other,
}

impl Input {
    pub(super) fn form(harness: Option<HarnessId>, questions: &[UserInputQuestion]) -> Self {
        // Only requestUserInput carries this marker. Approvals, MCP elicitations
        // and secret answers must never be copied into the transcript.
        if harness == Some(HarnessId::Codex) {
            let prompts: Vec<_> = questions
                .iter()
                .filter(|q| plan_wire::timeline_question(q))
                .map(|q| (q.id.clone(), q.question.clone()))
                .collect();
            if !prompts.is_empty() {
                return Self::CodexQuestions(prompts);
            }
        }
        Self::Other
    }

    pub(super) fn resolve(self, request: &str, answers: &[UserInputAnswer]) -> Value {
        let approved = matches!(self, Self::Plan)
            && matches!(answers, [answer] if answer.labels.as_slice() == ["Approve"]);
        let mut event = json!({"type":"inputResolved","request":request,"approvedPlan":approved});
        if let Self::CodexQuestions(prompts) = self {
            // The dock replies by field ID. The timeline pairs answers by position.
            let mut questions = Vec::with_capacity(prompts.len());
            let mut ordered = Vec::with_capacity(prompts.len());
            for (id, question) in prompts {
                questions.push(json!({"question":question}));
                if !answers.is_empty() {
                    ordered.push(
                        answers
                            .iter()
                            .find(|a| a.question_id == id)
                            .map(|a| a.labels.as_slice())
                            .unwrap_or_default(),
                    );
                }
            }
            event["questions"] = Value::Array(questions);
            event["answers"] = json!(ordered);
        }
        event
    }
}
