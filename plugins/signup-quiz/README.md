# 가입 퀴즈 애드온

`io.github.nyabia.signup-quiz`는 서버가 보유한 문제 은행에서 가입 확인 문제를 출제하는 `local-quiz` 제공자입니다.

- 가입자는 첫 단계에서 문제를 풀고, 서버가 정답을 확인하면 다음 단계에서 계정 정보를 입력합니다. 가입자에게는 현재 도전의 질문과 선택지만 전송됩니다. 선택지가 없으면 짧은 답변을 직접 입력하고, 문제 은행과 허용 답변은 관리자만 읽을 수 있습니다.
- 허용 답변에는 여러 별칭을 둘 수 있고, 앞뒤 공백 제거와 유니코드 NFC 정규화는 서버에서 검증합니다.
- 새로고침하면 현재 문제를 복원합니다. 각 문제 세트는 15분 뒤 만료되며, 제출하면 정답 여부와 관계없이 한 번만 사용됩니다. **새 문제 받기**를 선택할 때만 남은 교체 횟수를 차감합니다. 오답, 재사용, 비활성화·설정 변경 뒤의 도전은 가입을 통과시키지 않습니다.
- 관리자는 **관리 → 가입 퀴즈**에서 세트별 출제 수(1~20문항), 최대 새 문제 횟수(0 포함), 질문, 허용 답변, 선택지를 편집합니다. 넓은 화면에서는 여러 문제를 나란히 보며, 좁은 화면에서는 한 열로 편집합니다. 밝기와 강조색은 앱 설정을 따릅니다.
- 애드온은 자동 설치되지 않습니다. 승인된 패키지로 설치·활성화한 뒤 가입 확인 설정에서 선택해야 합니다.

릴리스 이미지에서 `./server extensions install plugins/signup-quiz --approve signup-captcha,admin-page`로 설치합니다. **관리 → 가입 퀴즈** 탭에서 문제 은행을 저장한 뒤 **가입 CAPTCHA**에서 가입 퀴즈를 선택합니다. 별도의 위젯 호스트나 사이트 키는 필요하지 않습니다. `admin-page`는 로그인한 관리자 권한으로 동작하므로 신뢰한 버전만 승인하세요.

기존 설치는 호스트만 교체해도 새 편집기로 바뀌지 않습니다. 새 패키지의 관리자 코드를 검토하고 `./server extensions update plugins/signup-quiz --approve-new-capabilities`로 갱신하세요. 문제 은행은 유지됩니다. **가입 CAPTCHA**에서 새 버전의 가입 퀴즈를 다시 선택하고 저장해야 가입이 재개됩니다.

Docker 이미지 빌드 시 Dioxus CSR 산출물이 `plugins/signup-quiz/admin/`에 복사되고, manifest의 `admin/index.html` 엔트리로 호스트의 관리자 애드온 페이지에서 제공합니다. 로컬 개발 검사는 다음과 같이 실행할 수 있습니다.

```sh
cargo test --locked --manifest-path plugins/signup-quiz/Cargo.toml
(cd plugins/signup-quiz && dx build --release --platform web --base-path ./ --cargo-args=--locked && sh package.sh target/dx/signup-quiz/release/web/public admin)
```

`dx build`는 설치된 wasm-bindgen 실행 파일의 호스트 libc 요구사항에 따라 컨테이너에서 실행하는 것이 권장됩니다.
