# 가입 CAPTCHA 설정

CAPTCHA는 기본으로 꺼져 있습니다. 켜면 공개 가입과 초대 링크 가입 모두에 적용됩니다. 로그인에는 적용하지 않습니다. 새 서버를 공개하기 전 최초의 **첫 관리자 계정 만들기**만 확인 없이 사용할 수 있습니다. 초대 링크로는 초기 관리자 권한을 만들 수 없습니다.

외부 서비스 대신 [가입 퀴즈](../plugins/signup-quiz/README.md)를 선택할 수도 있습니다. 가입자는 **가입 퀴즈 → 계정 정보** 순서로 진행합니다. 첫 단계에서는 질문만 표시하고, 서버에서 모든 답을 확인한 뒤에 사용자 이름과 비밀번호를 받습니다. 관리자는 주관식·선택형 문제와 허용 답안, 회당 출제 수, 교체 한도를 설정합니다. 오답을 제출하면 그 문제 세트는 닫히고, **새 문제 받기**를 선택할 때만 교체 횟수를 사용합니다. 외부 위젯이나 키는 필요하지 않습니다. 지식 문제를 풀었다는 사실 자체가 사람임을 증명하지는 않습니다.

## 외부 CAPTCHA 설치와 설정

1. 신뢰하는 패키지를 서버 CLI에서 설치하세요. 두 패키지를 모두 설치해도 한 번에 하나만 선택할 수 있습니다. 설치만으로는 가입 확인이 켜지지 않습니다.

   ```sh
   nyatilake extensions install plugins/recaptcha --approve signup-captcha
   nyatilake extensions install plugins/hcaptcha --approve signup-captcha
   ```

2. 앱과 쿠키를 공유하지 않는 별도 사이트에 위젯 주소를 준비하세요. 예를 들어 `PUBLIC_URL=https://social.example.org`이면 `NYATILAKE_CAPTCHA_WIDGET_ORIGIN=https://captcha.example.net`처럼 설정하세요. 운영 환경의 두 주소는 HTTPS여야 합니다. 포트만 다르거나 `captcha.example.org`처럼 같은 사이트에 속한 주소는 사용할 수 없습니다. 전용 호스트에서 `/extensions/signup-captcha/`만 NyatiLake 웹 서버로 전달하고 나머지는 404로 응답하세요. 프록시는 브라우저가 요청한 `Host`(포트 포함)와 `Sec-Fetch-*` 헤더를 보존해야 합니다. `X-Forwarded-Host`로 대체하지 말고, 위젯 응답에 `X-Frame-Options`나 `frame-ancestors 'self'`를 추가하지 마세요. 앱 프록시에서 `frame-src`를 제한한다면 정확한 위젯 origin만 추가하세요. 앱의 `script-src`에는 공급자 주소를 추가하지 마세요.
3. 공급자에서 **전용 위젯 호스트**를 등록하세요. Google은 [reCAPTCHA v2 체크박스](https://developers.google.com/recaptcha/docs/display)의 사이트 키와 해당 비밀 키를, hCaptcha는 [체크박스 사이트 키](https://docs.hcaptcha.com/)와 해당 계정 또는 사이트 키용 비밀 키를 사용하세요. 같은 키를 다른 양식에 재사용하지 마세요. 비밀 키는 승인한 각 웹 서버의 환경 변수 `NYATILAKE_RECAPTCHA_SECRET` 또는 `NYATILAKE_HCAPTCHA_SECRET`에 주입하세요. 관리 화면, CLI 인자, 저장소, 프록시 로그에는 넣지 마세요. 환경 값을 바꾼 뒤 각 웹 서버를 재시작해야 합니다.
4. **관리 → 확장 기능 → 가입 CAPTCHA**에서 활성화된 패키지와 공개 사이트 키를 선택하고 저장하세요. 이 화면은 서버에 비밀 키가 있는지만 표시하며 공급자에게 테스트 요청을 보내지 않습니다. 설치한 버전, 키, 위젯 주소가 맞는지 확인한 뒤, 전용 시험 계정과 승인받은 시험 환경에서 가입을 확인하세요.

잠시 가입 확인을 끄려면 같은 관리 화면에서 **사용 안 함**을 저장하세요. 선택된 패키지를 비활성화하거나 제거하거나 다른 버전으로 바꾸면 설정을 지우지 않고 가입을 막습니다. 로그인한 관리자만 설정을 해제하거나 사용 가능한 패키지와 공개 키를 다시 선택할 수 있습니다. 같은 digest의 승인된 패키지를 복원해도 다시 사용할 수 있습니다. 공급자 장애, 누락된 비밀 키, 잘못된 검증 응답도 가입을 허용하지 않습니다. 실패한 초대 가입에는 초대 횟수를 차감하지 않습니다.

### 시험 배포용 Docker Compose

[시험 배포](trial-instance.md)의 기본 Compose는 CAPTCHA 설정을 컨테이너에 넘기지 않습니다. 사용할 때만 [추가 Compose 파일](../deploy/compose.captcha.yaml)을 함께 지정하세요. `NYATILAKE_CAPTCHA_WIDGET_ORIGIN`은 필수이고, 선택한 공급자의 비밀 키 한 개만 비밀 저장소에서 Compose 환경에 주입하세요. `.env.river`에 보관하는 경우 저장소에 넣지 말고 읽기 권한을 제한하세요.

```sh
dc() { docker compose --env-file .env.river -f deploy/compose.yaml -f deploy/compose.captcha.yaml "$@"; }
dc config --quiet
```

이후 시험 배포의 시작·갱신에도 같은 `dc`를 사용하세요. `config`를 `--quiet` 없이 실행하면 다른 설정과 함께 비밀 키도 출력될 수 있습니다.

## 격리와 데이터

브라우저는 가입 화면에서 방문자가 **가입 확인 열기**를 선택할 때만 외부 SDK를 불러옵니다. 패키지에는 공급자 이름만 들어 있으며 실행 파일, HTML, 주소, 키를 추가할 수 없습니다. 호스트가 만든 별도 iframe만 SDK를 포함합니다. 이 문서의 CSP는 선택된 공급자의 승인된 HTTPS 출처만 허용하고, 정확한 앱 origin 이외의 문서에는 포함되지 않습니다. 앱과 위젯은 origin과 사이트가 다르고 위젯에 상위 창 탐색 권한을 주지 않습니다. 위젯은 `postMessage`로 가입 확인 결과만 보냅니다. 앱은 메시지 출처, 실제 iframe 창, 시도 식별자를 확인합니다.

서버 검증은 [Google siteverify](https://developers.google.com/recaptcha/docs/verify) 또는 [hCaptcha siteverify](https://docs.hcaptcha.com/#verify-the-user-response-server-side)에만 TLS 요청을 보냅니다. 요청에는 토큰과 비밀 키, hCaptcha에는 기대하는 사이트 키도 들어갑니다. 앱은 가입 아이디, 비밀번호, 초대 코드, 방문자 IP를 공급자에게 전달하지 않습니다. 방문자가 위젯을 열면 공급자가 브라우저 연결에서 IP와 기기 환경 정보를 직접 받을 수 있습니다. 공급자의 성공 판정, 위젯 호스트 이름, 확인 시각을 검증하고 계정을 만들기 직전에 설정이 바뀌지 않았는지 다시 확인합니다. 각 웹 서버는 검증 요청의 빈도·동시 실행 수·대기 시간·응답 크기를 제한합니다.

## 외부 요청 없는 확인

HTTP 위젯은 서로 다른 두 루프백 호스트에서만 설정할 수 있습니다(예: 앱 `127.0.0.1`, 위젯 `localhost`). 이 구성은 브라우저 격리·가입 차단을 확인하는 로컬 환경용이며 공급자 검증을 우회하지 않습니다. 공급자가 문서에 게시한 자동 통과 테스트 키는 저장할 수 없습니다. 외부 호출 없이 공급자 문서의 응답 형식을 테스트하려면 `cargo test --no-default-features --features server -p nyatilake captcha`를 실행하세요. 실제 위젯의 풀이 및 토큰 발급·검증까지 확인하려면 위젯 도메인에 등록한 별도 키와 외부 요청 승인, 참여자가 필요합니다.

공개 가입을 닫은 로컬 서버에서 브라우저 초기화 중 초대 링크가 보존되는지도 확인할 수 있습니다. 사용하지 않은 시험 초대 링크의 `#` 뒤 값만 `NYATILAKE_TEST_SIGNUP_INVITE` 환경 변수에 넣고 [Firefox 배포 검사](../scripts/check-release-web.py)를 실행하세요. 유효하거나 잘못된 링크를 열 때 각각 한 번 확인하는지 검사하며, 계정을 만들거나 초대 횟수를 차감하지 않습니다. 시험 링크는 명령 인자나 기록에 남기지 마세요.
