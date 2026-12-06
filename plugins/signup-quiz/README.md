# 가입 퀴즈 애드온

`io.github.nyabia.signup-quiz`는 서버가 보유한 문제 은행에서 가입 확인 문제를 출제하는 선택형 `local-quiz` 제공자입니다.

- 가입자에게는 현재 도전의 문제와 선택지만 전송됩니다. 문제 은행과 정답은 관리자만 읽을 수 있고 각 도전의 정답은 서버에서 검증합니다.
- 도전은 만료되고 한 번만 소비됩니다. 오답, 재사용, 비활성화·설정 변경 뒤의 도전은 가입을 통과시키지 않습니다.
- 관리자는 애드온의 `admin-page`에서 문제, 선택지, 정답, 출제 문항 수를 편집합니다.
- 애드온은 자동 설치되지 않습니다. 승인된 패키지로 설치·활성화한 뒤 가입 확인 설정에서 선택해야 합니다.

릴리스 이미지에서 `./server extensions install plugins/signup-quiz --approve signup-captcha,admin-page`로 설치합니다. **관리 → 확장 기능 → 관리자 페이지 열기**에서 문제 은행을 저장한 뒤 **가입 CAPTCHA**에서 가입 퀴즈를 선택합니다. 별도의 위젯 호스트나 사이트 키는 필요하지 않습니다. `admin-page`는 로그인한 관리자 권한으로 동작하므로 신뢰한 버전만 승인하세요.

Docker 이미지 빌드 시 Dioxus CSR 산출물이 `plugins/signup-quiz/admin/`에 복사되고, manifest의 `admin/index.html` 엔트리로 호스트의 관리자 애드온 페이지에서 제공합니다. 로컬 개발 검사는 다음과 같이 실행할 수 있습니다.

```sh
cargo check --manifest-path plugins/signup-quiz/Cargo.toml --target wasm32-unknown-unknown
(cd plugins/signup-quiz && dx build --release --platform web --base-path ./)
```

`dx build`는 설치된 wasm-bindgen 실행 파일의 호스트 libc 요구사항에 따라 컨테이너에서 실행하는 것이 권장됩니다.
