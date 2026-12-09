# NyatiLake - sftblw가 상상하던 연합우주 SNS 서버

NyatiLake(냐티레이크)는 ActivityPub 마이크로블로깅 서버입니다. 트위터처럼 글을 쓰고 사람을 팔로우하는 SNS인데, 같은 서버에 가입할 필요가 없습니다. 내 서버의 계정으로 다른 서버의 친구를 팔로우하고, 타임라인에서 그 친구의 글을 읽고 답글을 달 수 있습니다.

[프로젝트 소개 (GitHub Pages)](https://nyabia.github.io/nyatilake/) · [시험 운영 가이드](docs/trial-instance.md) · [변경 기록](changelog.md)

## 어떤 서버를 만들고 싶나

- **1명부터 5만 명까지.** 혼자 쓸 때는 웹 서버와 워커를 한 프로세스로 띄우고, 사람이 늘면 필요한 쪽을 따로 늘릴 수 있게 합니다. 5만 명은 설계 목표입니다. 지금까지 측정한 범위는 [타임라인 부하 검증](docs/timeline-workload.md)에 있습니다.
- **서버도 웹도 Rust로.** Dioxus로 서버와 웹 화면을 함께 만듭니다. 계정과 글은 PostgreSQL에, 첨부 파일은 S3 호환 저장소에 보관합니다. 백그라운드 작업과 실시간 알림에는 NATS를 씁니다.
- **코어에 넣을 기능은 직접 고릅니다.** Misskey의 기능을 전부 옮기는 게 목표는 아닙니다. 글을 쓰고 읽는 일, 사람을 팔로우하고 다른 서버와 소통하는 일에 집중합니다.
- **재미있는 기능은 플러그인으로.** 프로필의 [고양이 모드](plugins/iscat/README.md)나 작성창에서 그림을 그리는 [NyatiDraw](plugins/nyatidraw/README.md)처럼, 운영자가 자기 서버에 맞게 골라 쓰는 쪽을 지향합니다.
- **언젠가는 `lake.naru.cafe`도.** sftblw가 쓰는 이 서버를 NyatiLake로 교체하고 싶습니다. 다만 우선순위는 낮습니다.

## 지금 쓸 수 있는 것

[0.1.1](docs/changelog/v0.1.1.md)에서는 웹에서 글과 답글을 쓰고, 리노트하거나 인용하고, 이모지로 반응할 수 있습니다. 글에는 이미지나 투표를 붙일 수 있고, 홈·로컬·소셜·글로벌 타임라인에서 읽을 수 있습니다. 운영자는 공개 가입을 열거나 초대 링크로 회원을 받을 수 있습니다.

컨테이너로 설치할 때는 `ghcr.io/nyabia/nyatilake:v0.1.1`처럼 릴리스 버전을 지정하세요. 미릴리스 변경을 시험하려면 `:edge`를 씁니다. `edge`는 `main`에 푸시할 때마다 바뀌지 않고 [수동 발행](docs/trial-instance.md#처음-띄우기)할 때만 갱신됩니다. 두 태그 모두 Linux amd64·arm64를 지원합니다.

작성창에서 `$[`를 입력하면 MFM 함수를, `@`를 입력하면 계정을 고를 수 있습니다. 글 속 멘션은 프로필 사진, `@사용자@도메인`, 서버 아이콘 순서로 읽습니다. 지정 공개 글은 자신의 계정만 수신자로 지정해 나만 보는 메모로 쓸 수도 있습니다.

타임라인에서는 답글 위에 원문의 작성자·시간과 본문 한 줄을 표시합니다. 글 상세에서는 같은 원문을 작은 카드로 반복하지 않고 대화 순서대로 보여 줍니다. 읽을 수 없는 원문은 표시하지 않습니다. 민감한 첨부는 가려진 영역 어디를 눌러도 해당 첨부만 열립니다.

글 아래의 리액션 이모지는 본문 글자보다 크게 표시하고 반응 수는 작은 글씨로 유지합니다. 읽지 않은 알림이 있으면 PC와 모바일의 알림 아이콘에 점이 표시됩니다. 알림에서 답글과 인용은 타임라인과 같은 카드로 읽고 긴 글도 같은 방식으로 펼칩니다. 리액션 알림은 상대 이름, 리액션, 반응한 글 순서로 보여 줍니다.

북마크는 폴더마다 주소가 있어 새로고침하거나 뒤로 가도 해당 목록을 볼 수 있습니다. 1칼럼 모드에서도 위젯 탭으로 덱에 설정한 위젯을 열 수 있습니다.

여러 줄 MFM 아트에서는 이동하거나 확대한 글자·이모지가 옆줄에 겹칠 수 있습니다. 줄 높이는 그대로이고, 글 영역 밖으로 나간 부분만 잘립니다.

### 연합 경계

NyatiLake는 다른 서버와 WebFinger와 ActivityPub으로 통신합니다. 그렇다고 Misskey 클라이언트 API까지 호환하는 것은 아닙니다. 어떤 글과 활동을 주고받는지는 [연합 지원 범위](docs/federation-support.md)에, 다른 제품과 실제로 주고받아 확인한 항목은 [연합 검증](docs/federation-testing.md)에 정리했습니다. 기존 Misskey 도메인을 그대로 쓸 계획이라면 새 서버를 열기 전에 [이관 절차](docs/cutover.md)를 먼저 확인하세요.

연합을 켜면 다른 서버가 NodeInfo 2.1의 `software.repository`에서 [NyatiLake 소스 저장소](https://github.com/nyabia/nyatilake)를 찾을 수 있습니다. NodeInfo 2.0 응답은 그대로입니다.

## 로컬에서 실행하기

Rust stable과 `wasm32-unknown-unknown` 타깃, Dioxus CLI `0.7.10`(`dx`), `just`, Docker Compose, PostgreSQL 클라이언트 라이브러리(`libpq`)가 필요합니다.

```sh
cp .env.example .env
just db-up
just dev
```

브라우저에서 `http://localhost:8080`을 엽니다. 빈 서버에서는 첫 가입자가 관리자가 됩니다. 개발 환경은 기본적으로 외부와 연합하지 않습니다. 공개 도메인에 올릴 때는 위 개발 명령 대신 [단일 호스트 시험 운영 가이드](docs/trial-instance.md)를 따르세요. 첫 관리자 계정을 만들기 전에는 가입 화면을 외부에 열지 마세요.

## 더 읽기

- [설계 원칙](CORE_PRINCIPLES.md) · [아키텍처](docs/architecture.md) · [코드 읽기 지도](docs/source-map.md)
- [웹 API](docs/api.md) · [설계 결정과 그 이유](docs/decisions/README.md)

## Misskey와 라이선스

NyatiLake는 개발 과정에서 AI에 오픈소스 SNS인 [Misskey의 소스 코드](https://github.com/misskey-dev/misskey/tree/5163caea120c901017eb52da17332939d527b8f2)를 읽히고, 그 코드를 참고해 만들었습니다. NyatiLake도 Misskey와 같은 GNU AGPL v3를 사용합니다. 이 저장소의 라이선스는 [AGPL-3.0-only](LICENSE)입니다.

[플러그인 예외](PLUGIN-EXCEPTION.md)에 따라, 지정된 공개 인터페이스만 사용하는 독립 플러그인은 자체 라이선스를 선택할 수 있습니다. NyatiLake 본체를 수정한 코드나 Misskey에서 가져온 코드에는 이 예외가 적용되지 않습니다.

**주의:** NyatiLake는 아직 개발 중이며, 사람이 모든 동작을 이해하고 있지는 않습니다. 소위 말하는 ‘슬롭 소프트웨어’ 상태로, 이메일 본인 인증 같은 기본 기능도 일부 빠져 있습니다. 사용 중 데이터가 손실되거나 서버가 어느 날 갑자기 멈출 수 있습니다. 사용은 본인 책임입니다.
