use dioxus::prelude::*;
use gloo_net::http::Request;
use lucide_dioxus::{Check, CircleAlert, ListChecks, Plus, Save, Trash};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use web_sys::window;

const PACKAGE_ID: &str = "io.github.nyabia.signup-quiz";
const DEFAULT_MAX_REFRESHES: u16 = 2;
const MAX_QUESTIONS: usize = 200;
const MAX_QUESTION_COUNT: usize = 20;
const MAX_CHOICES: usize = 8;
const MAX_ALIASES: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct QuizSettings {
    count: usize,
    #[serde(default = "default_max_refreshes")]
    max_refreshes: u16,
    questions: Vec<QuizQuestion>,
}

#[derive(Clone, Debug, PartialEq)]
struct QuizQuestion {
    prompt: String,
    accepted_answers: Vec<String>,
    choices: Vec<String>,
}

impl Serialize for QuizQuestion {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[derive(Serialize)]
        struct TextWire<'a> {
            prompt: &'a str,
            accepted_answers: &'a [String],
        }

        #[derive(Serialize)]
        struct LegacyWire<'a> {
            prompt: &'a str,
            choices: &'a [String],
            answer: usize,
        }

        if self.choices.is_empty() {
            TextWire {
                prompt: &self.prompt,
                accepted_answers: &self.accepted_answers,
            }
            .serialize(serializer)
        } else {
            LegacyWire {
                prompt: &self.prompt,
                choices: &self.choices,
                answer: self
                    .accepted_answers
                    .first()
                    .and_then(|answer| answer.parse::<usize>().ok())
                    .unwrap_or_default(),
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for QuizQuestion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            prompt: String,
            #[serde(default)]
            accepted_answers: Vec<String>,
            #[serde(default)]
            choices: Vec<String>,
            #[serde(default)]
            answer: Option<usize>,
        }

        let wire = Wire::deserialize(deserializer)?;
        let accepted_answers = if wire.accepted_answers.is_empty() {
            wire.answer.map(|index| index.to_string()).into_iter().collect()
        } else {
            wire.accepted_answers
        };
        Ok(Self {
            prompt: wire.prompt,
            accepted_answers: if accepted_answers.is_empty() {
                vec![String::new()]
            } else {
                accepted_answers
            },
            choices: wire.choices,
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
struct SettingsResponse {
    revision: i64,
    value: Option<QuizSettings>,
}

#[derive(Serialize)]
struct SettingsInput {
    schema_version: i32,
    revision: i64,
    value: QuizSettings,
}

fn default_max_refreshes() -> u16 {
    DEFAULT_MAX_REFRESHES
}

fn default_settings() -> QuizSettings {
    QuizSettings {
        count: 1,
        max_refreshes: DEFAULT_MAX_REFRESHES,
        questions: vec![QuizQuestion {
            prompt: "2 + 2 = ?".into(),
            accepted_answers: vec!["4".into()],
            choices: Vec::new(),
        }],
    }
}

fn normalize_settings(mut settings: QuizSettings) -> QuizSettings {
    if settings.questions.is_empty() {
        settings.questions = default_settings().questions;
    }
    for question in &mut settings.questions {
        if question.accepted_answers.is_empty() {
            question.accepted_answers.push(String::new());
        }
    }
    settings.count = settings.count.clamp(1, MAX_QUESTION_COUNT).min(settings.questions.len());
    settings
}

fn digest_from_path() -> String {
    let Some(path) = window().and_then(|window| window.location().pathname().ok()) else {
        return String::new();
    };
    path.split('/').nth(4).unwrap_or_default().to_owned()
}

async fn load_settings(digest: &str) -> Result<SettingsResponse, String> {
    let url = format!("/api/admin/addins/{PACKAGE_ID}/settings?digest={digest}");
    let response = Request::get(&url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.ok() {
        return Err(format!("HTTP {}", response.status()));
    }
    response.json().await.map_err(|error| error.to_string())
}

async fn save_settings(digest: &str, input: &SettingsInput) -> Result<SettingsResponse, String> {
    let url = format!("/api/admin/addins/{PACKAGE_ID}/settings?digest={digest}");
    let response = Request::post(&url)
        .header("content-type", "application/json")
        .json(input)
        .map_err(|error| error.to_string())?
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.ok() {
        return Err(if response.status() == 409 {
            "설정이 다른 관리자에 의해 변경되었습니다. 새로고침 후 다시 저장해 주세요.".into()
        } else {
            format!("HTTP {}", response.status())
        });
    }
    response.json().await.map_err(|error| error.to_string())
}

fn validate_settings(settings: &QuizSettings) -> Result<(), String> {
    if !(1..=MAX_QUESTION_COUNT).contains(&settings.count) {
        return Err(format!("출제할 문제 수는 1~{MAX_QUESTION_COUNT}개여야 합니다."));
    }
    if settings.questions.is_empty() || settings.questions.len() > MAX_QUESTIONS {
        return Err(format!("문제는 1~{MAX_QUESTIONS}개까지 등록할 수 있습니다."));
    }
    if settings.count > settings.questions.len() {
        return Err("출제할 문제 수가 문제 은행보다 많습니다.".into());
    }
    for (index, question) in settings.questions.iter().enumerate() {
        if question.prompt.trim().is_empty() {
            return Err(format!("문제 {}의 질문을 입력해 주세요.", index + 1));
        }
        if question.choices.is_empty() {
            if question.accepted_answers.iter().all(|answer| answer.trim().is_empty()) {
                return Err(format!("문제 {}에 허용할 답변을 하나 이상 입력해 주세요.", index + 1));
            }
        } else if question.choices.len() < 2 {
            return Err(format!("문제 {}의 선택지는 2개 이상이어야 합니다.", index + 1));
        }
        if question.choices.len() > MAX_CHOICES {
            return Err(format!("문제 {}의 선택지는 {MAX_CHOICES}개까지입니다.", index + 1));
        }
        if question.choices.iter().any(|choice| choice.trim().is_empty()) {
            return Err(format!("문제 {}의 선택지를 모두 입력해 주세요.", index + 1));
        }
        if !question.choices.is_empty() {
            let Some(answer) = question.accepted_answers.first().and_then(|answer| answer.parse::<usize>().ok()) else {
                return Err(format!("문제 {}의 정답 선택지를 골라 주세요.", index + 1));
            };
            if answer >= question.choices.len() {
                return Err(format!("문제 {}의 정답 선택지가 유효하지 않습니다.", index + 1));
            }
        }
    }
    Ok(())
}

fn new_question() -> QuizQuestion {
    QuizQuestion {
        prompt: String::new(),
        accepted_answers: vec![String::new()],
        choices: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_questions_use_the_new_wire_shape() {
        let question = QuizQuestion {
            prompt: "Capital?".into(),
            accepted_answers: vec!["Paris".into(), "paris".into()],
            choices: Vec::new(),
        };
        assert_eq!(serde_json::to_value(question).unwrap(), json!({
            "prompt": "Capital?",
            "accepted_answers": ["Paris", "paris"]
        }));
    }

    #[test]
    fn choice_questions_preserve_the_legacy_wire_shape() {
        let question = QuizQuestion {
            prompt: "2 + 2?".into(),
            accepted_answers: vec!["1".into()],
            choices: vec!["3".into(), "4".into()],
        };
        assert_eq!(serde_json::to_value(question).unwrap(), json!({
            "prompt": "2 + 2?",
            "choices": ["3", "4"],
            "answer": 1
        }));
    }

    #[test]
    fn legacy_choice_questions_load_as_an_answer_index() {
        let question: QuizQuestion = serde_json::from_value(json!({
            "prompt": "2 + 2?",
            "choices": ["3", "4"],
            "answer": 1
        }))
        .unwrap();
        assert_eq!(question.accepted_answers, ["1"]);
        assert_eq!(question.choices, ["3", "4"]);
    }

    #[test]
    fn zero_redraws_do_not_disable_the_question() {
        let settings = normalize_settings(QuizSettings {
            count: 0,
            max_refreshes: 0,
            questions: vec![QuizQuestion {
                prompt: "unused".into(),
                accepted_answers: vec!["unused".into()],
                choices: Vec::new(),
            }],
        });
        assert_eq!(settings.count, 1);
        assert_eq!(settings.max_refreshes, 0);
        assert!(validate_settings(&settings).is_ok());
    }
}

#[component]
fn App() -> Element {
    let digest = use_signal(digest_from_path);
    let mut revision = use_signal(|| 0_i64);
    let mut settings = use_signal(default_settings);
    let mut status = use_signal(|| "불러오는 중…".to_owned());
    let mut status_error = use_signal(|| false);
    let mut loading = use_signal(|| true);
    let mut saving = use_signal(|| false);

    use_effect(move || {
        let digest = digest();
        spawn(async move {
            match load_settings(&digest).await {
                Ok(response) => {
                    revision.set(response.revision);
                    if let Some(value) = response.value {
                        settings.set(normalize_settings(value));
                    }
                    status.set("저장된 설정을 불러왔습니다.".into());
                }
                Err(error) => {
                    status_error.set(true);
                    status.set(format!("설정을 불러오지 못했습니다: {error}"));
                }
            }
            loading.set(false);
        });
    });

    let snapshot = settings();
    let question_count = snapshot.questions.len();
    let disabled = loading() || saving();
    rsx! {
        main { class: "quiz-editor",
            header { class: "quiz-header mb-6 flex items-start gap-3",
                div { class: "quiz-icon mt-1 rounded-xl p-2", aria_hidden: "true", ListChecks {} }
                div {
                    h1 { class: "text-2xl font-semibold tracking-tight", "가입 퀴즈 설정" }
                    p { class: "mt-2 text-sm leading-6 quiz-muted",
                        "짧은 답변과 여러 별칭을 기본으로 사용합니다. 선택지를 추가하면 가입자에게 선택형 문제로 표시됩니다."
                    }
                }
            }
            form { class: "space-y-5", onsubmit: move |event| {
                event.prevent_default();
                if disabled { return; }
                let value = normalize_settings(settings());
                if let Err(error) = validate_settings(&value) {
                    status_error.set(true);
                    status.set(error);
                    return;
                }
                settings.set(value.clone());
                let digest = digest();
                let input = SettingsInput { revision: revision(), schema_version: 1, value };
                saving.set(true);
                status_error.set(false);
                status.set("저장하는 중…".into());
                spawn(async move {
                    match save_settings(&digest, &input).await {
                        Ok(response) => {
                            revision.set(response.revision);
                            status.set("저장했습니다.".into());
                        }
                        Err(error) => {
                            status_error.set(true);
                            status.set(format!("저장하지 못했습니다: {error}"));
                        }
                    }
                    saving.set(false);
                });
            },
                section { class: "quiz-panel p-4 sm:p-5",
                    div { class: "grid gap-4 sm:grid-cols-2",
                        label { class: "block text-sm font-medium", r#for: "question-count",
                            "세트에서 출제할 문제 수"
                            input {
                                id: "question-count", class: "mt-2 block w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                r#type: "number", min: "1", max: "20", inputmode: "numeric", required: true,
                                value: "{snapshot.count}", disabled,
                                oninput: move |event| if let Ok(value) = event.value().parse::<usize>() {
                                    settings.write().count = value;
                                }
                            }
                            span { class: "mt-2 block text-xs text-slate-500 dark:text-slate-400", "문제 은행에서 이 수만큼 무작위로 출제합니다." }
                        }
                        label { class: "block text-sm font-medium", r#for: "max-refreshes",
                            "최대 새 문제 횟수"
                            input {
                                id: "max-refreshes", class: "mt-2 block w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                r#type: "number", min: "0", max: "65535", inputmode: "numeric", required: true,
                                value: "{snapshot.max_refreshes}", disabled,
                                oninput: move |event| if let Ok(value) = event.value().parse::<u16>() {
                                    settings.write().max_refreshes = value;
                                }
                            }
                            span { class: "mt-2 block text-xs text-slate-500 dark:text-slate-400", "0으로 설정하면 새 문제를 다시 받을 수 없습니다." }
                        }
                    }
                }
                p { class: if status_error() { "quiz-status quiz-error" } else { "quiz-status" }, role: "status", aria_live: "polite",
                    if status().starts_with("저장했습니다") || status().starts_with("저장된") {
                        Check { class: "mr-1 inline-block h-4 w-4 align-[-.2em] text-emerald-600" }
                    } else if status_error() {
                        CircleAlert { class: "mr-1 inline-block h-4 w-4 align-[-.2em] text-amber-600" }
                    }
                    "{status()}"
                }
                div { class: "quiz-actions",
                    button {
                        r#type: "button", disabled: disabled || question_count >= MAX_QUESTIONS,
                        onclick: move |_| settings.write().questions.push(new_question()),
                        Plus {} "문제 추가"
                    }
                    button {
                        class: "quiz-primary", r#type: "submit", disabled,
                        if saving() { "저장하는 중…" } else { Save {} "설정 저장" }
                    }
                }
                div { class: "quiz-grid",
                for (question_index, question) in snapshot.questions.iter().enumerate() {
                    section { key: "question-{question_index}", class: "quiz-panel quiz-question p-4 sm:p-5",
                        header { class: "mb-4 flex items-center justify-between gap-3",
                            h2 { class: "text-lg font-semibold", "문제 {question_index + 1}" }
                            button {
                                class: "quiz-danger",
                                r#type: "button", disabled: disabled || question_count <= 1,
                                aria_label: "문제 {question_index + 1} 삭제", title: "문제 삭제",
                                onclick: move |_| if settings.read().questions.len() > 1 {
                                    let mut draft = settings.write();
                                    draft.questions.remove(question_index);
                                    draft.count = draft.count.min(draft.questions.len());
                                },
                                Trash {} span { class: "sr-only", "문제 삭제" }
                            }
                        }
                        label { class: "block text-sm font-medium", r#for: "prompt-{question_index}",
                            "질문"
                            textarea {
                                id: "prompt-{question_index}", class: "mt-2 min-h-24 w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                required: true, disabled, value: "{question.prompt}",
                                oninput: move |event| settings.write().questions[question_index].prompt = event.value(),
                            }
                        }
                        if question.choices.is_empty() {
                            div { class: "mt-5 space-y-3",
                                div { class: "flex items-end justify-between gap-3",
                                    div {
                                        h3 { class: "text-sm font-semibold", "허용할 답변" }
                                        p { class: "mt-1 text-xs text-slate-500 dark:text-slate-400", "공백과 유니코드 정규화는 서버에서 검증합니다." }
                                    }
                                    button {
                                        class: "inline-flex min-h-11 items-center gap-2 rounded-lg border border-slate-300 px-3 py-2 text-sm font-medium hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50 dark:border-slate-700 dark:hover:bg-slate-800",
                                        r#type: "button", disabled: disabled || question.accepted_answers.len() >= MAX_ALIASES,
                                        onclick: move |_| settings.write().questions[question_index].accepted_answers.push(String::new()),
                                        Plus {} "답변 추가"
                                    }
                                }
                                for (answer_index, answer) in question.accepted_answers.iter().enumerate() {
                                    div { key: "answer-{question_index}-{answer_index}", class: "flex items-center gap-2",
                                        label { class: "sr-only", r#for: "answer-{question_index}-{answer_index}", "허용 답변 {answer_index + 1}" }
                                        input {
                                            id: "answer-{question_index}-{answer_index}", class: "min-h-11 min-w-0 flex-1 rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                            r#type: "text", required: answer_index == 0, disabled, value: "{answer}",
                                            placeholder: "예: nyati", autocomplete: "off",
                                            oninput: move |event| settings.write().questions[question_index].accepted_answers[answer_index] = event.value(),
                                        }
                                        button {
                                            class: "inline-flex min-h-11 min-w-11 items-center justify-center rounded-lg border border-slate-300 text-slate-600 hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800",
                                            r#type: "button", disabled: disabled || question.accepted_answers.len() <= 1,
                                            aria_label: "허용 답변 {answer_index + 1} 삭제", title: "답변 삭제",
                                            onclick: move |_| if settings.read().questions[question_index].accepted_answers.len() > 1 {
                                                settings.write().questions[question_index].accepted_answers.remove(answer_index);
                                            },
                                            Trash {} span { class: "sr-only", "답변 삭제" }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "mt-5 space-y-2",
                                label { class: "block text-sm font-semibold", r#for: "correct-choice-{question_index}",
                                    "정답 선택지"
                                    select {
                                        id: "correct-choice-{question_index}", class: "mt-2 min-h-11 w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                        required: true, disabled,
                                        onchange: move |event| settings.write().questions[question_index].accepted_answers = vec![event.value()],
                                        {
                                            let selected = question.accepted_answers.first().and_then(|answer| answer.parse::<usize>().ok());
                                            rsx! {
                                                option { value: "", disabled: true, selected: selected.is_none(), "정답을 선택하세요" }
                                                for (choice_index, choice) in question.choices.iter().enumerate() {
                                                    option { value: "{choice_index}", selected: selected == Some(choice_index), "{choice_index + 1}. {choice}" }
                                                }
                                            }
                                        }
                                    }
                                }
                                p { class: "text-xs text-slate-500 dark:text-slate-400", "선택형 문제의 정답은 관리자에게만 저장되며 가입자에게 전송되지 않습니다." }
                            }
                        }
                        div { class: "mt-5 rounded-xl border border-dashed border-slate-300 p-3 dark:border-slate-700",
                            label { class: "flex min-h-11 cursor-pointer items-center gap-3 text-sm font-medium",
                                input {
                                    r#type: "checkbox", class: "h-5 w-5 accent-teal-700", disabled,
                                    checked: !question.choices.is_empty(),
                                    onchange: move |event| {
                                        let mut draft = settings.write();
                                        if event.checked() {
                                            if draft.questions[question_index].choices.is_empty() {
                                                draft.questions[question_index].choices = vec![String::new(), String::new()];
                                            }
                                            draft.questions[question_index].accepted_answers = vec!["0".into()];
                                        } else {
                                            draft.questions[question_index].choices.clear();
                                            draft.questions[question_index].accepted_answers = vec![String::new()];
                                        }
                                    },
                                }
                                "선택지 표시"
                            }
                            p { class: "mt-1 text-xs text-slate-500 dark:text-slate-400", "선택지를 비워 두면 가입자가 직접 짧은 답변을 입력합니다." }
                            if !question.choices.is_empty() {
                                div { class: "mt-3 space-y-2",
                                    for (choice_index, choice) in question.choices.iter().enumerate() {
                                        div { key: "choice-{question_index}-{choice_index}", class: "flex items-center gap-2",
                                            label { class: "sr-only", r#for: "choice-{question_index}-{choice_index}", "선택지 {choice_index + 1}" }
                                            input {
                                                id: "choice-{question_index}-{choice_index}", class: "min-h-11 min-w-0 flex-1 rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                                r#type: "text", required: true, disabled, value: "{choice}", placeholder: "선택지 {choice_index + 1}",
                                                oninput: move |event| settings.write().questions[question_index].choices[choice_index] = event.value(),
                                            }
                                            button {
                                                class: "inline-flex min-h-11 min-w-11 items-center justify-center rounded-lg border border-slate-300 text-slate-600 hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800",
                                                r#type: "button", disabled: disabled || question.choices.len() <= 2,
                                                aria_label: "선택지 {choice_index + 1} 삭제", title: "선택지 삭제",
                                                onclick: move |_| if settings.read().questions[question_index].choices.len() > 2 {
                                                    settings.write().questions[question_index].choices.remove(choice_index);
                                                },
                                                Trash {} span { class: "sr-only", "선택지 삭제" }
                                            }
                                        }
                                    }
                                    button {
                                        class: "inline-flex min-h-11 items-center gap-2 rounded-lg border border-slate-300 px-3 py-2 text-sm font-medium hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50 dark:border-slate-700 dark:hover:bg-slate-800",
                                        r#type: "button", disabled: disabled || question.choices.len() >= MAX_CHOICES,
                                        onclick: move |_| settings.write().questions[question_index].choices.push(String::new()),
                                        Plus {} "선택지 추가"
                                    }
                                }
                            }
                        }
                    }
                }
                }
                div { class: "quiz-actions",
                    button {
                        r#type: "button", disabled: disabled || question_count >= MAX_QUESTIONS,
                        onclick: move |_| settings.write().questions.push(new_question()),
                        Plus {} "문제 추가"
                    }
                    button {
                        class: "quiz-primary",
                        r#type: "submit", disabled,
                        if saving() { "저장하는 중…" } else { Save {} "설정 저장" }
                    }
                }
            }
        }
    }
}

fn main() {
    // The host owns the versioned iframe URL; this editor has no browser routes.
    let history = std::rc::Rc::new(dioxus::history::MemoryHistory::default());
    dioxus::LaunchBuilder::web()
        .with_cfg(dioxus::web::Config::new().history(history))
        .launch(App);
}
