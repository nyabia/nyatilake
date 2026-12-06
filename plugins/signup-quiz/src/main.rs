use dioxus::prelude::*;
use gloo_net::http::Request;
use serde::{Deserialize, Serialize};
use web_sys::window;

const PACKAGE_ID: &str = "io.github.nyabia.signup-quiz";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct QuizSettings {
    count: usize,
    questions: Vec<QuizQuestion>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct QuizQuestion {
    prompt: String,
    choices: Vec<String>,
    answer: usize,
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

fn default_settings() -> QuizSettings {
    QuizSettings {
        count: 1,
        questions: vec![QuizQuestion {
            prompt: "2 + 2 = ?".into(),
            choices: vec!["3".into(), "4".into()],
            answer: 1,
        }],
    }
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

#[component]
fn App() -> Element {
    let digest = use_signal(digest_from_path);
    let mut revision = use_signal(|| 0_i64);
    let mut settings = use_signal(default_settings);
    let mut status = use_signal(|| "불러오는 중…".to_owned());
    let mut loading = use_signal(|| true);

    use_effect(move || {
        let digest = digest();
        spawn(async move {
            match load_settings(&digest).await {
                Ok(response) => {
                    revision.set(response.revision);
                    if let Some(value) = response.value {
                        settings.set(value);
                    }
                    status.set("저장된 설정을 불러왔습니다.".into());
                }
                Err(error) => status.set(format!("설정을 불러오지 못했습니다: {error}")),
            }
            loading.set(false);
        });
    });

    let question_count = settings().questions.len();
    rsx! {
        main { class: "editor",
            h1 { "가입 퀴즈 설정" }
            p { "가입 시 표시할 문제를 고르고 정답을 설정합니다. 서버는 선택한 문제의 정답을 저장하고, 가입자에게는 문제와 선택지만 보냅니다." }
            div { class: "toolbar",
                label { "출제할 문제 수 "
                    input {
                        r#type: "number", min: "1", max: "20", value: "{settings().count}", disabled: loading(),
                        oninput: move |event| {
                            if let Ok(value) = event.value().parse::<usize>() {
                                let bank_size = settings.read().questions.len().max(1);
                                settings.write().count = value.clamp(1, 20).min(bank_size);
                            }
                        }
                    }
                }
                button { class: "primary", disabled: loading(), onclick: move |_| {
                    let value = settings();
                    let digest = digest();
                    let input = SettingsInput { revision: revision(), schema_version: 1, value };
                    spawn(async move {
                        status.set("저장하는 중…".into());
                        match save_settings(&digest, &input).await {
                            Ok(response) => {
                                revision.set(response.revision);
                                status.set("저장했습니다.".into());
                            }
                            Err(error) => status.set(format!("저장하지 못했습니다: {error}")),
                        }
                    });
                }, "저장" }
            }
            p { class: "status", role: "status", "{status()}" }
            if loading() {
                p { "설정을 불러오는 중입니다…" }
            } else {
                for (question_index, question) in settings().questions.iter().enumerate() {
                    div { class: "question",
                        div { class: "question-head",
                            h2 { "문제 {question_index + 1}" }
                            button { class: "danger", disabled: question_count <= 1, onclick: move |_| {
                                let can_remove = settings.read().questions.len() > 1;
                                if can_remove {
                                    let mut settings = settings.write();
                                    settings.questions.remove(question_index);
                                    settings.count = settings.count.min(settings.questions.len().max(1));
                                }
                            }, "삭제" }
                        }
                        label { "문제"
                            textarea {
                                value: "{question.prompt}",
                                oninput: move |event| settings.write().questions[question_index].prompt = event.value(),
                            }
                        }
                        p { "선택지" }
                        for (choice_index, choice) in question.choices.iter().enumerate() {
                            div { class: "choice",
                                input {
                                    r#type: "radio", name: "answer-{question_index}",
                                    checked: question.answer == choice_index,
                                    aria_label: "문제 {question_index + 1} 선택지 {choice_index + 1}을 정답으로 지정",
                                    onchange: move |_| settings.write().questions[question_index].answer = choice_index,
                                }
                                input {
                                    r#type: "text", aria_label: "선택지 {choice_index + 1}", value: "{choice}",
                                    oninput: move |event| settings.write().questions[question_index].choices[choice_index] = event.value(),
                                }
                                button { class: "danger", disabled: question.choices.len() <= 2, onclick: move |_| {
                                    let mut settings = settings.write();
                                    let question = &mut settings.questions[question_index];
                                    question.choices.remove(choice_index);
                                    if question.answer == choice_index {
                                        question.answer = 0;
                                    } else if question.answer > choice_index {
                                        question.answer -= 1;
                                    }
                                }, "삭제" }
                            }
                        }
                        button { class: "secondary", disabled: question.choices.len() >= 8, onclick: move |_| {
                            settings.write().questions[question_index].choices.push("새 선택지".into());
                        }, "선택지 추가" }
                    }
                }
                button { class: "secondary", onclick: move |_| {
                    settings.write().questions.push(QuizQuestion {
                        prompt: "새 문제".into(),
                        choices: vec!["선택지 1".into(), "선택지 2".into()],
                        answer: 0,
                    });
                }, "문제 추가" }
            }
        }
    }
}

fn main() {
    dioxus::launch(App);
}
