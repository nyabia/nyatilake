# NyatiLake

NyatiLake는 Misskey 인스턴스를 기존 주소에서 교체할 수 있도록 설계한 연합 마이크로블로깅 서버다. Dioxus Fullstack과 서버·WASM 공통 MFM 라이브러리를 사용한다. 라이선스는 [AGPL-3.0-only](LICENSE)다. 아직 태그 릴리스는 없다.

## 현재 구현

글·답글·리노트·인용, 투표, 첨부와 Unicode·커스텀 이모지 리액션을 지원한다. 표시 이름 안의 이모지는 승인된 항목만 짝으로 넘겨 이미지로 보이고, 이름 문자열은 원본 그대로 읽기 가능한 레이블로 남는다. 팔로우·승인, 차단·뮤트, 북마크와 알림을 사용할 수 있다. 홈·로컬·소셜 타임라인은 실시간으로 갱신되며 덱과 1칼럼 화면을 제공한다.

순수 리노트는 누가 리노트했는지 원글 작성자 위에 한 줄로 표시하고, 원글에 답글과 리액션을 달 수 있다. 인용은 허가 상태에 따라 카드 또는 링크로 나타난다. 공개와 홈 범위 리노트는 취소할 수 있다.

공개 글과 프로필은 서버에서 렌더링한다. 리모트 글의 HTML 본문은 파서로 해석한 타입 요소로만 화면에 그리고, 미리보기와 검색에는 평문만 쓴다. 모바일 화면과 PWA 설치를 지원하며 웹 UI의 기본 언어는 한국어다. 관리자는 서버 정보와 정책, 가입·초대, 첨부 한도, 회원과 커스텀 이모지를 관리할 수 있다. [API와 제약](docs/api.md)

리모트 글의 첨부와 계정 사진·배너, 표시 이름의 원격 이모지는 두 방식으로 보인다. 기본값인 `REMOTE_MEDIA_PROXY=false`에서는 서버가 미디어를 대신 가져오지 않고 같은 출처 첨부 주소도 제공하지 않는다. 공개·홈 범위 글의 첨부와 리모트 프로필 이미지는 조건을 만족한 발신 HTTPS 주소로 브라우저가 직접 요청하고, 제한된 글의 첨부는 수신자 전용 주소를 드러내지 않도록 사용 불가로 표시한다. 프록시를 켜면 서버가 주소와 응답을 검증해 같은 출처 주소로 제공한다. 타임라인과 글 카드의 작성자 아바타도 같은 규칙을 따른다. 로컬 작성자는 첨부와 같은 `/media/…` 주소, 리모트 작성자는 프록시를 켠 경우 `/profile-media/계정ID/avatar`, 끈 경우 조건을 만족한 직접 HTTPS 주소다. 목록 조회는 저장된 검증 값을 한 번의 묶음 조회로 싣고 피드를 조립하는 동안 원격 주소를 새로 가져오지 않으며, 저장된 아바타가 없는 계정의 표시는 기존과 같다.

본문의 유튜브 영상 링크는 본문 아래에 클릭 로딩 블록을 둔다. 누르기 전에는 유튜브로 요청을 보내지 않고 자동재생도 하지 않는다. 누른 뒤에는 개인정보 강화 플레이어(youtube-nocookie.com)에서 영상을 불러오고 링크는 본문에 그대로 남는다.

Misskey의 계정·관계·글과 첨부 참조를 옮기는 도구가 있다. 기존 주소와 연합 식별자를 보존하며 로컬 전용 글은 제외한다. 이관 전에 원본 스키마와 지원하지 않는 인증 방식을 확인해야 한다. [이관 절차](docs/cutover.md) · [첨부 복원](docs/cutover-media.md)

## 시험 배포

새 도메인에서 시작하려면 [단일 호스트 Docker 배포](docs/trial-instance.md)를 따른다. PostgreSQL·NATS·S3 호환 저장소와 같은 빌드의 서버·웹 파일이 필요하다. 서버 바이너리는 `--role all|web|worker`로 역할을 선택한다. 여러 웹·워커는 같은 PostgreSQL·NATS·객체 저장소를 사용한다.

새 인스턴스는 공개 가입이 닫힌 상태로 시작한다. 외부에 공개하기 전에 공개 홈에서 **첫 관리자 계정 만들기**를 선택해 가입한다. 이후 관리 화면에서 공개 가입을 켜거나 초대 링크를 발급할 수 있다. 기존 로컬 계정이나 이관된 계정은 원래 권한을 따른다. 계정 설정에서 현재 비밀번호를 확인하고 새 비밀번호로 바꿀 수 있다. 변경한 브라우저는 로그인 상태를 유지하고 다른 기기는 다시 로그인해야 한다.

## 개발 실행

필수 도구는 Rust stable과 `wasm32-unknown-unknown`, just, Dioxus CLI 0.7.10, Docker Compose, PostgreSQL 클라이언트 라이브러리(`libpq`; Arch/CachyOS는 `postgresql-libs`, Windows는 PostgreSQL 설치본의 `lib` 디렉터리를 `PQ_LIB_DIR`로 지정)다.

```bash
cp .env.example .env
just db-up
just dev
```

`http://localhost:8080`에 접속한다. `PUBLIC_URL`은 접속 주소와 정확히 맞춰야 하며 마이그레이션은 서버 시작 시 적용한다. `just dev`는 `dx serve`를 사용해 서버와 WASM을 함께 stable로 빌드한다. 개발 Compose는 서비스 포트를 localhost에 바인딩한다. `just db-down`은 볼륨을 삭제하지 않는다.

웹에서 첫 관리자를 만들거나 다음 CLI 명령을 사용할 수 있다. 비밀번호는 12자 이상이다. 일반 계정은 `--admin`을 생략하고 봇은 `--bot`을 지정한다.

```bash
read -rs NYATILAKE_ACCOUNT_PASSWORD
export NYATILAKE_ACCOUNT_PASSWORD
cargo run --no-default-features --features server -- create-account USERNAME --admin
unset NYATILAKE_ACCOUNT_PASSWORD
```

설정 우선순위는 CLI > 환경변수(`.env` 포함) > 기본값이다. DB·NATS·S3·첨부 설정은 [.env.example](.env.example)을 참고한다. 연합은 개발 환경에서 기본적으로 꺼져 있으며 외부 연합을 켜려면 HTTPS `PUBLIC_URL`이 필요하다.

## 배포 빌드

빈 출력 디렉터리에서 같은 빌드의 서버와 웹 자산을 만든다.

```sh
host=$(rustc -vV | awk '/^host:/ {print $2}')
dx build --release --platform web @client --wasm-split \
  @server --server --target "$host" --no-default-features --features server
```

`target/dx/nyatilake/release/web/`의 서버와 `public/`을 함께 배치한다. Linux 런타임에는 `libpq.so.5`와 시스템 CA 인증서가 필요하다. 기존 도메인 교체는 [전환 절차](docs/cutover.md)를 따른다. Firefox와 geckodriver가 있는 환경에서는 실행 중인 후보에 `python3 scripts/check-release-web.py http://127.0.0.1:8080`을 실행해 공개·로그인·앱 화면을 확인한다.

## 검증

`just fmt`, `just check`, `just lint`, `just test`와 `just docs`를 제공한다. 문서 검사는 Python 3와 Pandoc으로 Markdown을 렌더링하고 저장소 내부 파일·앵커 링크를 확인한다. 환경 의존 `cargo test`는 기본 제외하며 `NYATILAKE_TEST_DATABASE_URL`과 `NYATILAKE_TEST_NATS_URL`에는 비어 있는 격리 환경만 지정한다.

브라우저의 작성·읽기 흐름과 격리 서비스의 인증·권한·실시간 전달을 확인했다. [제품별 연합 검증](docs/federation-testing.md)과 [합성 부하 시험](docs/timeline-workload.md)은 조건과 미검증 범위를 설명한다. 대규모 부하와 다중 노드 장애 복구의 전체 운영 시나리오는 검증되지 않았다.

## 연합 경계

WebFinger와 ActivityPub으로 계정 조회·팔로우·글·답글·삭제·리액션을 주고받는다. 상대 제품명으로 기능을 추측하지 않고 서명·객체 소유권·공개 범위와 안전한 외부 연결을 검사한다. 받는 객체·활동과 아직 받지 않는 형식의 목록은 [연합 지원 범위](docs/federation-support.md), 이를 지탱하는 서명·소유권·공개 범위 조건은 [연합 안전 계약](docs/architecture.md#federation-safety), 제품별 확인 범위는 [연합 검증](docs/federation-testing.md)에 둔다.
원격 프로필과 글의 독립적인 ActivityStreams 확장은 제품·용어별 허용 목록 없이 무시한다. 알려진 확장 어휘와 이름공간만 공유하는 신규 용어도 같다. `@context`가 계정·권한·공개 범위 등 해석에 쓰이는 정의를 바꾸면 문서를 거부한다. 수신·조회하는 연합 JSON은 문서당 200 KiB, 깊이 32, 노드 10,000개까지다. `@context`의 내부 노드도 문서 전체 한도에 포함한다.

## 기술 문서와 참고 자료

- [소스 읽기 지도](docs/source-map.md) · [아키텍처](docs/architecture.md) · [설계 원칙](CORE_PRINCIPLES.md) · [결정 색인](docs/decisions/README.md)
- [웹 API](docs/api.md) · [대기열과 로그](docs/queue-monitoring.md) · [변경 기록](changelog.md) · [작업 지침](AGENTS.md)
- 로그인과 이모지 선택기는 서버와 브라우저가 같은 [한국어 Fluent 리소스](locales/ko.ftl)를 사용한다.

`ref-misskey/`는 Git 추적에서 제외된 [Misskey 공식 소스](https://github.com/misskey-dev/misskey) 체크아웃이다. 확인한 소스는 develop 브랜치의 커밋 `5163caea120c901017eb52da17332939d527b8f2`(2026-11-11), package.json 버전 `2026.11.0-beta.1`이며 라이선스는 GNU AGPL v3다.
