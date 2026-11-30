# NyatiLake

NyatiLake는 Misskey 인스턴스를 기존 주소에서 교체할 수 있도록 설계한 연합 마이크로블로깅 서버다. Dioxus Fullstack과 서버·WASM 공통 MFM 라이브러리를 사용한다. 호스트는 [AGPL-3.0-only](LICENSE)이며 독립 플러그인에는 [공개 인터페이스에 한한 §7 추가 권한](PLUGIN-EXCEPTION.md)이 있다. 아직 태그 릴리스는 없다.

## 현재 구현

글·답글·리노트·인용, 투표, 첨부와 Unicode·커스텀 이모지 리액션을 지원한다. 표시 이름 안의 이모지는 승인된 항목만 짝으로 넘겨 이미지로 보이고, 이름 문자열은 원본 그대로 읽기 가능한 레이블로 남는다. 팔로우·승인, 차단·뮤트, 북마크와 알림을 사용할 수 있다. 홈·로컬·소셜 타임라인은 실시간으로 갱신되며 덱과 1칼럼 화면을 제공한다.

모바일 앱 상단 한 줄에는 메뉴·로고·홈·로컬·소셜이 있고 검색은 메뉴 안에 있다. 하단 한 줄에는 프로필 사진·타임라인·알림·글쓰기가 있다. 사진을 누르면 내 프로필이나 로그아웃을 고를 수 있다.
데스크톱 앱의 사이드바 접기·펼치기 선택은 해당 브라우저에서 새로고침해도 유지된다. 모바일 메뉴의 열림 상태는 저장하지 않는다.

순수 리노트는 누가 리노트했는지 원글 작성자 위에 한 줄로 표시하고, 원글에 답글과 리액션을 달 수 있다. 공개 글은 공개 또는 홈으로, 홈 글은 홈으로 리노트할 수 있다. 같은 버튼을 다시 누르면 취소된다. 인용은 리노트 옆 옵션 메뉴에서 별도로 시작하며 허가 상태에 따라 카드 또는 링크로 나타난다.
원격 공개 글에 인용 정책이 없으면 인용할 수 있다. 수동 승인만 허용하는 글은 원저자가 그 인용에 발급한 증표를 확인해야 카드로 표시한다. 일반 본문 링크는 인용으로 처리하지 않는다. [연합 지원 범위](docs/federation-support.md)

글의 **리액션한 사람 보기**에서 이모지별 참여자를 확인할 수 있다. 이 목록에서 이모지를 선택해도 내 리액션은 달라지지 않는다. 첨부 그림을 열었을 때 같은 글에 공개된 그림이 더 있으면 화면 화살표나 키보드의 좌우 방향키로 이동한다. 아직 펼치지 않은 민감한 첨부는 건너뛴다.

공개 글과 프로필은 서버에서 렌더링한다. 리모트 글의 HTML 본문은 파서로 해석한 타입 요소로만 화면에 그리고, 미리보기와 검색에는 평문만 쓴다. 모바일 화면과 PWA 설치를 지원하며 웹 UI의 기본 언어는 한국어다. 관리자는 서버 정보와 정책, 가입·초대, 첨부 한도, 회원과 커스텀 이모지를 관리할 수 있다. [API와 제약](docs/api.md)

프로필은 로컬 계정의 짧은 이름과 `사용자@이서버`를 모두 받는다. 원격 계정은 저장된 철자가 우선이고, 대소문자만 다른 이름은 한 계정으로 식별할 수 있을 때 연다. 프로필 주소를 여는 것만으로 외부 서버에 요청하지 않는다.
원격 MFM의 `border` 안에서도 배경색과 글자색을 표시한다. 비로그인 방문자는 아직 저장되지 않은 계정이라도 원문이 해당 멘션의 웹 프로필 주소를 함께 제공하면 그 주소로 이동할 수 있다.
로그인한 사용자가 글의 원격 멘션을 누르면 저장된 프로필을 연다. 처음 보는 계정이면 같은 클릭으로 원래 서버에서 확인한 뒤 열며, 조회 버튼을 한 번 더 누를 필요가 없다.
우리 서버에서 글을 보내면 본문에서 확인된 계정과 답글 상대가 ActivityPub `Mention`으로 전달된다. 단순히 글을 배달받은 팔로워에게는 멘션을 만들지 않는다.

설정 → 프로필의 **고양이 모드**는 한국어·일본어·영어 새 글에 적용된다. 수신한 Misskey 고양이 계정은 원문을 보존하고 화면에서만 냥체와 프로필 귀를 표시한다. [isCat 패키지와 Wasmtime 훅](plugins/iscat/README.md)

**공개 프로필 확장:** 신뢰하는 패키지 디렉터리를 서버에서 `extensions install <package-dir>`로 설치한다. 웹 호스트를 다시 빌드하거나 복제본마다 패키지를 복사할 필요는 없다. `extensions list`로 설치 상태와 digest를 확인한다. 업데이트는 `extensions update <package-dir>`이며 새 권한 그룹을 요청하면 검토 후 `--approve-new-capabilities`를 명시해야 한다. 관리 화면의 **확장 기능**에서 승인 범위를 보고 켜거나 끌 수 있다. 같은 속성을 쓰는 다른 확장이 있으므로 끄는 것은 값 삭제가 아니다. 기존 서비스에 처음 도입할 때는 [구·신 버전 전환 순서](docs/trial-instance.md#여러-웹-복제본을-순차-교체할-때)를 지킨다.

설정 → 화면에서는 덱 모드를 선택한 뒤 이 기기에서 쓸 칼럼 순서를 바꿀 수 있다. 서버 관리 → 작업 모니터링은 PostgreSQL 발송 큐와 NATS 소비자를 조회한다. [수치 해석과 장애 확인](docs/queue-monitoring.md)

작성창은 파일 선택·이미지 붙여넣기·드래그앤드롭을 지원한다. 관리 → **확장 기능**에서 [NyatiDraw](plugins/nyatidraw/README.md)를 켜면 첨부 오른쪽의 연필로 그림을 그려 PNG를 초안에 추가한다. 이 패키지는 자동 설치되지 않으므로 릴리즈 이미지에서 `./server extensions install plugins/nyatidraw`로 먼저 설치한다. 이모지 피커는 그룹과 최근 선택 14개를 제공하고 일반 이모지는 서버에 포함된 Twemoji를 쓴다.
첨부는 작성창 순서대로 표시하고 ActivityPub에서도 같은 순서로 보낸다.

개인 설정에서 밝게·어둡게, 강조색과 다섯 단계 글씨 크기를 고른다. 기본값은 보통이며 이전 기본 크기는 큼이다. 상세 날짜는 브라우저 시간대를 따르고, 서버 렌더링은 관리 화면에서 지정한 시간대를 사용한다.

관리 → **커스텀 이모지 → 알려진 원격 이모지**에서 코드나 서버로 찾고 원하는 항목을 누른다. 원본과 다른 로컬 코드를 쓸 수 있고 분류·별칭·라이선스 등을 검토한 뒤 복사한다. **로컬 이모지**에서는 등록된 항목을 골라 수정한다.

글의 더보기 → **글 수정 · 이력**에서 본문과 내용 경고를 고칠 수 있다. 첨부·투표·공개 범위는 그대로이고 원문을 읽을 수 있는 사람만 수정 이력을 본다. 알려진 피어에는 같은 글 ID로 ActivityPub `Update`를 전달한다. 이미 외부로 전달한 글의 사본을 이 서버가 회수할 수는 없다.

**지우고 다시쓰기**는 수정 이력과 다른 기능이다. 내 글의 더보기에서 열어 다시 작성하고, 전송할 때 원글 삭제를 확인한다. 게시가 성공하면 새 글 ID를 받는다. 새 글을 기다리지 않고 원글부터 내려야 할 때만 작성창의 **먼저 지우기**를 쓴다.

첨부 이미지는 기본적으로 긴 변 `MEDIA_MAX_DIMENSION`(2560) 이내 WebP로 변환하고, 그림마다 **고화질**을 켜면 긴 변 `NOTE_ATTACHMENT_HQ_MAX_EDGE`(8192)·3,200만 px·`NOTE_ATTACHMENT_HQ_MAX_BYTES`(12 MiB) 이내 뷰어를 만든다. 어느 쪽이든 타임라인 미리보기는 긴 변 `NOTE_ATTACHMENT_PREVIEW_EDGE`(960)·`NOTE_ATTACHMENT_PREVIEW_MAX_BYTES`(512 KiB) 이내 정지 WebP이며 원본을 확대하지 않는다. 입력 파일은 `MAX_UPLOAD_BYTES` 이하만 받는다.

미디어 저장소는 S3/R2 버킷 하나(`S3_BUCKET`)다. 우리 첨부·이모지와 검증한 원격 사본은 이 버킷의 서로 다른 키에 저장한다. `S3_PUBLIC_BASE_URL`을 설정하면 공개 이미지는 해당 버킷의 일반 객체 URL로 제공한다. 서명이나 URL 만료 시각은 없다. 비워 두면 앱이 바이트를 전달한다. 브라우저에 원격 원본 주소를 넘기지 않는다. 앱은 버킷 ACL을 생성·변경하지 않으며, 익명 읽기를 허용할 범위는 운영자가 설정한다. [저장소 설정](docs/trial-instance.md)

원격 첨부는 40 MiB, 원격 이모지·프로필 이미지는 12 MiB까지 받는다. 리디렉션 대상도 연결 전에 다시 검사한다. 프록시로 제공하는 공개 프로필 사진은 브라우저 재검증을 지원한다. [상한 근거](docs/decisions/20261113-02-remote-retention.md)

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

연합을 켠 서버는 로그인 없이 `GET /.well-known/nodeinfo`로 NodeInfo 2.0·2.1 문서 주소를 알린다. 문서는 서버 이름과 소프트웨어 버전, 지원 프로토콜, 공개 가입 여부, 로컬 등록 계정 수를 제공한다. 원격 계정 캐시는 사용자 수에 포함하지 않는다.

WebFinger와 ActivityPub으로 계정 조회·팔로우·글·답글·삭제·리액션을 주고받는다. 상대 제품명으로 기능을 추측하지 않고 서명·객체 소유권·공개 범위와 안전한 외부 연결을 검사한다. 받는 객체·활동과 아직 받지 않는 형식의 목록은 [연합 지원 범위](docs/federation-support.md), 이를 지탱하는 서명·소유권·공개 범위 조건은 [연합 안전 계약](docs/architecture.md#federation-safety), 제품별 확인 범위는 [연합 검증](docs/federation-testing.md)에 둔다.
`Person`의 공개 속성은 활성 패키지가 선언한 절대 IRI와 값 형식이 일치할 때만 확장 데이터로 읽는다. 등록되지 않은 속성은 보존을 보장하지 않는다. 수신 활동과 원격 계정·글 조회의 JSON 본문 상한은 문서당 **10 MiB**다. 확장 선언 개수, 전체 노드 수, 서비스 자체 중첩 깊이로는 제한하지 않는다. JSON 파서의 스택 보호와 계정·권한·공개 범위 검증은 유지한다. [제품별 상한과 선택 근거](docs/decisions/20261125-activitystreams-extensions.md#activitypub-문서-크기)

로컬 프로필의 표시 이름·소개에 사용된 커스텀 이모지는 공개 actor와 프로필 `Update`의 `Person.tag`에 싣는다. 원격 글의 HTML에 문자로 적힌 `:코드:`는 그 글의 검증된 `Emoji` 태그와 일치할 때만 이미지로 표시한다. 코드 블록과 인라인 코드 안에서는 원문을 유지한다.

## 기술 문서와 참고 자료

- [소스 읽기 지도](docs/source-map.md) · [아키텍처](docs/architecture.md) · [설계 원칙](CORE_PRINCIPLES.md) · [결정 색인](docs/decisions/README.md)
- [웹 API](docs/api.md) · [대기열과 로그](docs/queue-monitoring.md) · [변경 기록](changelog.md) · [작업 지침](AGENTS.md)
- 작업 분담과 모델 사용 기준을 개인화하려면 저장소 루트에 `USER_DEV_POLICY.md`를 둔다. 선택 사항이며 커밋하지 않는다.
- 로그인과 이모지 선택기는 서버와 브라우저가 같은 [한국어 Fluent 리소스](locales/ko.ftl)를 사용한다.

`ref-misskey/`는 Git 추적에서 제외된 [Misskey 공식 소스](https://github.com/misskey-dev/misskey) 체크아웃이다. 확인한 소스는 develop 브랜치의 커밋 `5163caea120c901017eb52da17332939d527b8f2`(2026-11-11), package.json 버전 `2026.11.0-beta.1`이며 라이선스는 GNU AGPL v3다.
