# 새 도메인에서 NyatiLake 시험 운영하기

`social.example`에서 빈 인스턴스를 시작하는 단일 호스트 예다. 한 앱 프로세스가 웹과 워커를 함께 실행하고 PostgreSQL 18, NATS JetStream, Silo가 각각 이름 있는 볼륨에 상태를 보관한다. 앱의 HTTP 포트만 호스트 루프백에 열린다. 준비물은 Linux amd64 또는 arm64의 Docker와 Compose v2, 공개할 도메인의 DNS·HTTPS 리버스 프록시다. [Dockerfile](../Dockerfile) · [시험용 Compose](../deploy/compose.yaml)

## 처음 띄우기

저장소 루트에서 Bash로 실행한다. 운영할 도메인을 처음부터 `RIVER_PUBLIC_URL`에 지정한다. 이 주소로 만든 계정과 글에는 해당 도메인이 연합 식별자의 일부로 남는다. 새 인스턴스는 빈 DB와 버킷을 사용한다. 기존 인스턴스를 같은 도메인에서 교체할 때에는 [별도의 이관 절차](cutover.md)를 따른다.

릴리스 이미지는 Linux amd64·arm64가 같은 태그를 쓴다. 아래 `docker pull`은 호스트에 맞는 이미지를 선택한다. 소스에서 직접 빌드하려면 첫 두 줄 대신 `image=nyatilake:river-$(git rev-parse --short HEAD)`와 `docker build -t "$image" .`를 실행한다.

정식 버전을 운영할 때는 예제처럼 버전 태그를 지정한다. 미릴리스 변경을 시험할 때만 `image=ghcr.io/nyabia/nyatilake:edge`를 쓴다. `edge`는 `main`에 푸시해도 자동으로 바뀌지 않는다. 발행 권한이 있는 관리자가 GitHub Actions의 **Project checks → Run workflow**에서 `main`을 선택하고 `Publish the Linux edge image from main after checks pass`를 체크해 실행한다. CLI에서는 `gh workflow run ci.yml --repo nyabia/nyatilake --ref main -f publish_edge=true`로 같은 작업을 요청한다. 프로젝트 검사와 Linux amd64·arm64 양쪽 기동 검사를 통과해야 `edge`가 바뀐다. 커밋별 태그나 `latest`는 발행하지 않는다.

```bash
image=ghcr.io/nyabia/nyatilake:v0.1.6
docker pull "$image"
(
  umask 077
  set -C
  {
    echo "RIVER_IMAGE=$image"
    echo 'RIVER_PUBLIC_URL=https://social.example'
    echo 'RIVER_PORT=8080'
    echo 'RIVER_FEDERATION_ENABLED=false'
    for name in DB_ROOT_PASSWORD DB_PASSWORD S3_ROOT_PASSWORD S3_APP_PASSWORD; do
      echo "RIVER_${name}=$(openssl rand -hex 32)"
    done
  } > .env.river
)
dc() { docker compose --env-file .env.river -f deploy/compose.yaml "$@"; }
dc config --quiet
dc up -d --wait
```

이미지에는 같은 빌드에서 나온 최적화 서버와 브라우저 자산이 들어간다. 첫 빌드는 Rust·Dioxus와 의존성을 내려받아 두 대상을 컴파일한다. 자원이 작은 운영 호스트에는 같은 CPU 아키텍처의 빌드 호스트에서 만든 이미지를 옮겨도 된다. 호스트 포트가 사용 중이면 `.env.river`에서 `RIVER_PORT`를 바꾸고 프록시 대상에도 반영한다. 비밀번호 파일은 처음 한 번 생성하고 볼륨과 함께 보관한다. PostgreSQL 최초 초기화에서 만든 앱 계정은 이 DB를 소유한다. 기본 Silo 구성의 앱은 `nyatilake` 버킷 하나를 사용한다.

### 자원 예산

아래는 현재 소스 기준이다. 위의 구버전 이미지에는 새 설정이 적용되지 않는다. 직접 실행하면 표의 환경변수를 쓰고, Compose에서는 `.env.river`에 `RIVER_`를 붙여 지정한 뒤 `dc up -d --wait`로 적용한다. 설정이 없으면 기본값을 쓴다.

| 환경변수 | 기본값 | 적용 범위 |
|---|---:|---|
| `DB_POOL_SIZE` | 8 | 프로세스당 PostgreSQL 연결 상한. 1 이상, PostgreSQL 18의 전체 백엔드 표현 한도 262,143 이하. 실제로는 DB의 `max_connections`와 남은 슬롯에 맞춘다. |
| `MEDIA_CONCURRENCY` | 2 | 프로세스당 업로드와 원격 캐시 채우기에 각각 적용한다. 레거시 이모지 변환도 별도 슬롯을 쓴다. |
| `FEDERATION_INBOX_CONCURRENCY` | 16 | 웹 프로세스당 연합 수신. 서명 확인 뒤 발신 서버별로 이 값의 1/4까지 허용한다(내림, 최소 1). |
| `FEDERATION_DELIVERY_CONCURRENCY` | 4 | 워커 프로세스당 연합 HTTP 발송. 공유 소비자의 미확인 한도와 목적지별 혼잡 제어도 적용된다. |
| `OUTBOX_LIMIT` | 10000 | 미발행 이벤트와 미완료 연합 발송의 적체를 각각 검사하는 DB 기준값. |
| `REMOTE_CACHE_MAX_BYTES` | 536870912 | 사이트 아이콘을 제외한 원격 캐시의 실제 파일 크기 합계(512 MiB). |
| `REMOTE_CACHE_MAX_OBJECTS` | 16384 | 같은 캐시의 파일 수. 별도 미리보기도 포함하므로 최소 2. |
| `REMOTE_SITE_ICON_LIMIT` | 64 | 별도 사이트 아이콘 캐시의 개수. 용량은 개수 × 32 KiB. |
| `REMOTE_CACHE_DAYS` | 7 | 새로 저장하는 사본의 유효 일수(1~65,535). 기존 사본은 저장 당시의 만료 시각을 유지한다. |
| `LINK_CARD_CACHE_ENTRIES` | 1024 | DB 공유 링크 카드 수. 0이면 새 외부 수집을 끈다. |

작업 수와 예산은 별도 표시가 없으면 양의 정수다. 캐시와 대기열 설정은 같은 DB를 쓰는 모든 프로세스에서 맞춘다. `all`은 웹과 워커가 한 풀을 공유한다. 웹과 워커를 나누면 각 풀의 상한에 복제본 수를 곱해 합산하고 CLI·마이그레이션·관리 접속 여유를 남긴다.

개인 서버에서 메모리가 빠듯하면 `RIVER_MEDIA_CONCURRENCY=1`, `RIVER_FEDERATION_INBOX_CONCURRENCY=4`, `RIVER_FEDERATION_DELIVERY_CONCURRENCY=1`, `RIVER_DB_POOL_SIZE=4`부터 시험한다. 링크 미리보기가 필요 없다면 `RIVER_LINK_CARD_CACHE_ENTRIES=0`으로 둔다. 캐시 상한만 줄이면 같은 파일을 더 자주 내려받아 변환하고 S3에 쓸 수 있다. 저장량과 요청 비용을 함께 본다.

회원 수만으로 동시 작업 수를 정하지 않는다. [작업 모니터링](queue-monitoring.md)에서 가장 오래된 대기 시간, 재시도, DB 풀 대기를 비교한다. DB가 이미 밀리면 워커만 늘리지 않는다. 새 JetStream 소비자 `deliveries`는 기본 미확인 한도가 전체 16건이다. 더 높은 병렬성이 필요하면 브로커의 `max_ack_pending`도 맞춘다. 앱은 기존 스트림·소비자의 용량을 덮어쓰지 않는다.

### 외부 S3/R2만 사용하기

새 인스턴스에 `RIVER_S3_BUCKET`, `RIVER_S3_REGION`(R2: `auto`), `RIVER_S3_ENDPOINT`, `RIVER_S3_ACCESS_KEY_ID`, `RIVER_S3_SECRET_ACCESS_KEY`를 지정한다. 기본 파일을 먼저 해석하므로 위에서 만든 Silo용 비밀번호 변수도 그대로 둔다. 첫 기동 전부터 다음 [Compose 오버레이](../deploy/compose.external-s3.yaml)를 함께 쓰면 Silo와 버킷 초기화 컨테이너를 띄우지 않는다. `!reset`을 지원하는 Compose v2가 필요하다.

```bash
dc() { docker compose --env-file .env.river -f deploy/compose.yaml -f deploy/compose.external-s3.yaml "$@"; }
dc config --services  # app, postgres, nats
```

`RIVER_S3_ENDPOINT`는 앱의 읽기·쓰기용이다. 브라우저용 `RIVER_S3_PUBLIC_BASE_URL`은 서버의 `S3_PUBLIC_BASE_URL`에 전달된다. 기존 서버의 객체 이관이나 이미 실행 중인 Silo 중지는 자동으로 수행하지 않는다.

### 이메일 연동

기본은 꺼져 있다. 메일을 쓰려면 `.env.river`에 아래 항목을 지정한 뒤 `dc up -d --wait`로 적용한다. 직접 실행할 때는 `RIVER_` 대신 `NYATILAKE_`를 사용한다.

```dotenv
RIVER_SMTP_HOST=smtp.example.org
RIVER_SMTP_FROM=no-reply@example.org
RIVER_SMTP_MODE=tls
RIVER_SMTP_PORT=465
RIVER_SIGNUP_EMAIL_REQUIRED=false
```

운영 주소는 HTTPS여야 한다. `tls`는 기본 465번, `starttls`는 587번을 쓴다. 인증이 필요하면 `RIVER_SMTP_USERNAME`과 `RIVER_SMTP_PASSWORD`를 함께 환경 변수로 전달한다. 발신 주소는 표시 이름 없이 지정한다. 부분 설정이나 SMTP 없이 가입 인증만 켠 구성은 시작하지 않는다. `loopback-test`는 공개 주소와 SMTP가 모두 루프백인 격리 시험에만 쓰며 인증 정보를 허용하지 않는다.

`RIVER_SIGNUP_EMAIL_REQUIRED=true`면 일반 공개 가입·초대 가입에서 이메일 확인이 필요하다. 첫 관리자와 CLI로 만드는 계정은 예외다. 기존 회원은 계정 설정에서 본인의 이메일을 등록·변경·해제한다. 확인 코드는 15분 동안 한 번만 사용할 수 있다. 주소 하나는 한 계정에만 연결된다. 로그인 화면의 비밀번호 찾기는 등록 여부를 공개하지 않는다. 인증 앱이 있으면 재설정에도 OTP가 필요하고, 성공하면 모든 세션이 종료된다.

### 첫 관리자

첫 웹 가입자가 이 서버의 관리자가 된다. 처음에는 HTTPS 프록시 접근을 운영자에게만 열고, 설정한 도메인의 공개 홈에서 **첫 관리자 계정 만들기**를 선택한다. 가입을 마치면 초기 설정이 끝나고 일반 공개 가입은 닫혀 있다.

CLI로 먼저 관리자를 만들 수도 있다. 아래 명령은 Bash 프롬프트에서 입력한 비밀번호를 CLI 프로세스에 전달한다. 비밀번호는 12자 이상이다.

```bash
read -rsp '첫 관리자 비밀번호: ' NYATILAKE_ACCOUNT_PASSWORD && echo
export NYATILAKE_ACCOUNT_PASSWORD
dc exec -T -e NYATILAKE_ACCOUNT_PASSWORD app /app/server create-account admin --admin
unset NYATILAKE_ACCOUNT_PASSWORD
```

### Docker 없이 배포 빌드 만들기

네이티브 서버와 브라우저 자산을 직접 패키징하려면 저장소 루트에서 다음과 같이 빌드한다.

```sh
host=$(rustc -vV | awk '/^host:/ {print $2}')
dx build --release --platform web @client --wasm-split --cargo-args=--locked \
  @server --server --target "$host" --no-default-features --features server --cargo-args=--locked
```

`target/dx/nyatilake/release/web/`의 서버 실행 파일과 같은 빌드의 `public/`을 함께 배포한다. Linux 실행 환경에는 `libpq.so.5`와 CA 인증서가 필요하다. 서버를 띄운 뒤 `python3 scripts/check-release-web.py http://127.0.0.1:8080`으로 공개 페이지와 로그인 화면을 확인할 수 있다.

### 미디어 전달 방식

[미디어 조회 원칙](../CORE_PRINCIPLES.md#미디어-조회)에 따라 서버 전체의 전달 방식은 `S3_PUBLIC_BASE_URL` 하나로 고른다.

- **비워 두면 앱 프록시:** 앱이 저장소에서 읽어 전달한다. 버킷을 외부에 공개할 필요가 없다.
- **지정하면 S3 직접 제공:** 공개 버킷 또는 CDN의 서명 없는 객체 URL을 쓴다. 기존 앱 주소나 원격 사본을 준비하는 경로는 해당 URL로 이동한다.

두 방식 모두 파일 주소를 아는 사람은 로그인 없이 읽을 수 있다. 초안·팔로워 한정·지정 공개 글의 첨부와 미리보기, 다운로드, 프로필 이미지, 이모지와 원격 사본도 같다. 글의 공개 범위는 글과 링크를 보여 줄 대상을 정한다. 팔로우 해제나 차단으로 이미 공유한 파일 주소를 회수할 수는 없다.

직접 제공의 기본 URL은 버킷 루트다. R2 공개 도메인은 `https://media.example.org`, 경로 방식 S3는 `https://objects.example.org/nyatilake`처럼 지정한다. 자격 증명·쿼리·프래그먼트 없이 HTTPS를 쓰며 HTTP는 루프백에서만 허용된다. `S3_PREFIX`는 앱이 붙이므로 기본 URL에 중복해 넣지 않는다.

예를 들어 `.env.river`에 `RIVER_S3_PUBLIC_BASE_URL=https://media.example.org`와 `RIVER_S3_PREFIX=river`를 지정하면 `https://media.example.org/river/attachments/…`에서 파일을 읽는다. 기존 버킷은 객체가 저장된 접두사를 그대로 쓴다.

직접 제공 시 운영자가 미디어 객체의 익명 GET·HEAD를 허용한다. 목록 조회와 쓰기는 공개하지 않는다. 다른 출처에서 제공하면 브라우저의 이미지 자르기와 다운로드를 위해 자격 증명 없는 GET에 CORS(`Access-Control-Allow-Origin: *`)도 허용한다. 앱은 버킷이나 CDN 정책을 바꾸지 않는다. 접근 로그에 첨부 주소·쿼리·Referer를 남기지 않는다. [기존 연합 주소 유지](cutover-media.md#기존-주소-유지)

## 브라우저에서 확인하기

호스트의 HTTPS 프록시에서 해당 도메인을 `127.0.0.1:8080`으로 연결하고 원래 Host와 요청 경로를 보존한다. `/api/stream`의 SSE 응답은 버퍼링을 끄고 연결을 유지하며, 프록시의 본문 크기 제한은 원하는 앱 업로드 한도에 맞춘다. 기본 앱 한도는 12 MiB다. 공개 HTTPS 주소로 다음 흐름을 확인한다.

1. 서버 소개에서 로그인한 뒤 `/admin`에서 이름·소개를 저장한다. 가입은 처음에 닫혀 있다. ‘누구나 이 서버에 계정 만들기 허용’을 켜고 저장한다.
2. 별도 브라우저의 서버 소개에서 ‘계정 만들기’로 일반 회원을 만든다. 사진 한 장을 첨부해 공개 글을 쓰고 다른 브라우저에서 글과 사진을 확인한다. 관리자가 가입을 다시 닫으면 홈에서 가입 버튼이 사라지고 기존 회원은 계속 로그인할 수 있다. 소수만 받을 때는 공개 가입을 닫아 둔 채 ‘서버 관리 → 초대 링크’에서 사용 한도를 정해 발급한다. 초대 주소는 발급 직후 복사한다. 같은 화면에서 사용 횟수를 확인하거나 링크를 폐기할 수 있다. 가입한 회원은 ‘서버 관리 → 회원 목록’에서 찾는다.
3. 실제 원격 서버와 시험할 때 `.env.river`에 `RIVER_FEDERATION_ENABLED=true`를 저장하고 `dc up -d --wait`를 실행한다. 공개 HTTPS에서 새로 쓴 글로 팔로우·글·답글을 양쪽 계정에서 확인한다. 피어가 실제로 읽는 WebFinger·actor·inbox도 같은 도메인으로 프록시해야 한다. [격리된 제품별 검증 범위](federation-testing.md)
4. 미디어 기본 URL을 바꿔 적용했다면 합성 파일로 첨부·미리보기·다운로드, 프로필 사진, 설치한 서버 아이콘, 이모지, 원격 이미지의 응답 경로를 확인한다. 직접 제공 시 객체 URL을 쿠키 없이 열고 앱에서 파일을 내려받아 본다. 팔로워 한정 글은 비로그인 상태에서 조회할 수 없지만, 따로 복사해 둔 파일 주소는 열려야 한다. [이미지 장애 확인](queue-monitoring.md#이미지가-보이지-않을-때)

## 로그와 업데이트

```bash
dc logs --since=15m --timestamps app nats
dc exec -T postgres psql -XAtq -v ON_ERROR_STOP=1 -U nyatilake -d nyatilake < scripts/monitor/queues.sql
dc exec -T nats wget -qO- 'http://127.0.0.1:8222/jsz?accounts=true&streams=true&consumers=true' |
  python3 scripts/monitor/jetstream.py
```

Compose는 서비스당 로그를 10 MiB씩 3개까지 회전한다. 기본 로그 수준은 `info`이며 Dioxus의 파일 업로드 요청 덤프는 제외한다. `.env.river`의 `RIVER_LOG`로 필터를 조정한다. 장기 보관과 알림은 호스트의 로그 수집기에 연결한다. 연합이 꺼져 있으면 발송 스트림이 비어 있을 수 있다. [대기열·재시도·이미지 장애 해석](queue-monitoring.md)

버전을 올릴 때는 쓰기를 멈춘 시점의 PostgreSQL·객체 저장소·JetStream 상태와 비밀 설정, 직전 이미지 태그를 함께 보관한다. 새 커밋에서 다른 태그로 이미지를 빌드하고 `.env.river`의 `RIVER_IMAGE`를 바꾼 뒤 `dc up -d --wait`로 적용한다. 서버는 시작할 때 DB 마이그레이션을 실행한다. 스키마가 바뀐 버전을 되돌릴 때는 이전 이미지와 호환되는 데이터 백업도 필요하다. `dc down`은 서비스를 내리고 볼륨을 유지한다.

### 여러 웹 복제본을 순차 교체할 때

단일 호스트의 `dc up`은 무중단 배포가 아니다. 순차 교체에서는 이전 브라우저가 이미 받은 WASM이 **나중에** 여는 덱·관리 화면의 청크도 제공해야 한다. 이전·후보 이미지의 `public/`을 각각 추출하고 [자산 합집합 도구](../scripts/retain-release-assets.py)로 비공개 스테이징 디렉터리를 준비한다.

```sh
python3 scripts/retain-release-assets.py staging/assets previous/public candidate/public
python3 scripts/retain-release-assets.py --check staging/assets previous/public candidate/public
```

1. 프록시의 `/assets/`를 준비한 읽기 전용 정적 경로로 원자적으로 전환한다. `index.html`, HTML 페이지와 API는 각 빌드의 서버가 제공한다. 활성 해시 URL은 덮어쓰거나 청소하지 않는다. 장기 열린 탭을 지원하는 기간 동안 이전 자산을 유지한다.
   해시가 없는 자산은 바이트가 같아야 한다. 도구가 충돌을 보고하거나 `/wasm/`처럼 버전 없는 경로를 쓰는 빌드라면 두 버전에 같은 URL을 무작위 분산하지 않는다. 해시 경로를 쓰도록 빌드하거나 HTML·초기화 요청을 같은 버전으로 고정한 뒤 전환한다.
2. 컬럼·메시지·API는 이전 웹과 워커가 계속 읽고 쓸 수 있도록 먼저 추가한다. 필수 입력 추가, 컬럼 삭제·이름 변경, JetStream 토큰 형식 교체는 동시에 하지 않는다. 이전 워커가 해석하지 못하는 작업을 만들면 기존 큐를 먼저 비우고 역할별로 전환해야 한다. DB 잠금은 마이그레이션의 중복 실행만 막으며 형식 호환성을 보장하지 않는다.
3. 후보 한 대의 `/api/site` 준비 상태와 [브라우저 검사](../scripts/check-release-web.py)를 확인한 뒤 부하분산기에 넣는다. 기존 탭에서 아직 열지 않은 화면을 열어 본다. 업데이트 중 게시·조회·실시간 재연결과 [두 워커의 대기열](queue-monitoring.md)을 확인한 뒤 이전 서버를 차례로 drain한다.
4. 되돌릴 때는 새 DB를 예전 덤프로 덮어쓰지 않는다. 확장형 변경이라면 트래픽과 워커를 이전 빌드로 돌리고 두 세대 자산은 그대로 둔다. 다운그레이드할 수 없는 데이터 변환은 별도의 쓰기 중단·복구 계획이 필요하다.

답글 수신자 직접 지정을 처음 도입할 때는 새 앱과 API를 함께 전환한다. `notes.reply_recipient_ids`는 nullable이므로 이전 행과 구 웹의 쓰기는 `NULL`을 유지하고, 새 수신자 조회는 `NULL`일 때에만 원글 작성자(인용은 원문의 작성자)를 후보로 복구한다. 빈 배열과 `NULL`은 같지 않다. 구 웹은 공개·홈 수동 선택을 무시하므로 같은 글의 ActivityPub 공개 조회나 수정 발송에서도 구 규칙을 적용할 수 있다. 구 발송 워커는 수동으로만 추가한 팔로워가 아닌 원격 계정을 배달 자격 검사에서 제외할 수 있다. 스키마를 먼저 적용하고 워커와 외부 요청을 처리하는 웹을 모두 새 버전으로 바꾼 뒤 새 작성창에 트래픽을 연다. 새 열을 내리는 마이그레이션은 저장된 직접 지정 목록을 잃는다. 마이그레이션은 기존 `notes`의 제약을 검사하고 일반 인덱스를 `accounts`에 만들므로 대형 DB에서는 잠금과 쓰기 중단 시간을 별도로 검토한다.

글 수정 기능을 처음 도입할 때에는 기존 웹이 계속 글을 제공하는 동안 발송 워커를 먼저 교체한다. 이전 워커는 일반 `Note`의 `Update`를 인식하지 못하므로 새 편집 요청을 받는 웹을 먼저 올리지 않는다. `all` 역할만 쓰는 설치는 전환 동안 잠시 `web`과 `worker`를 분리하거나 작성 트래픽을 drain한다. 되돌리기 전에도 새 발송을 중단하고 이미 적재한 `Update`를 새 워커로 처리한다.

고양이 모드를 처음 패키지로 전환할 때에는 **기존 설정과 `accounts.is_cat`을 지우지 않는다.** 기존 바이너리는 이 열만 알고 패키지 비활성화를 따르지 않는다. 구·신 웹/워커가 함께 있는 동안에는 isCat을 활성 상태로 유지하고 다른 패키지를 설치하거나 속성 쓰기를 열지 않는다. 새 프로필·관리 API 요청을 구 웹으로 보내지 않도록 세대별로 라우팅하거나, 후보 풀로 트래픽을 한 번에 전환한다. 두 세대에서 바꾼 고양이 값이 상대 세대의 Actor 응답에도 반영되는지 확인하고, 이전 프로세스를 모두 drain한 뒤 확장 관리를 연다. 구버전으로 되돌리면 새 속성은 그 바이너리가 발신하지 못한다. 외부에 이미 전달된 Actor를 롤백으로 회수할 수도 없다.

NyatiDraw를 처음 선언형 패키지로 전환할 때도 **이전 웹 빌드가 제공하던 연필 버튼은 DB의 활성 상태를 보지 않는다.** 새 웹과 서버를 한 세대로 제공하고 이전 클라이언트가 남은 동안에는 관리 화면에서 끈 것이 구 버전에도 소급 적용된다고 보지 않는다.

NyatiDraw는 서버 시작 시 자동 설치하지 않는다. 구 서버가 새 `webapp.actions` 매니페스트를 읽지 못하므로 모든 웹·워커 복제본의 실행 이미지 digest를 확인한 뒤 릴리즈 이미지에서 `./server extensions install plugins/nyatidraw`를 실행한다. `extensions list`나 준비 상태 응답만으로는 빌드가 같은지 알 수 없다.

매니페스트를 모르는 빌드로 완전한 롤백이 필요할 동안은 설치를 미룬다. 설치 뒤에는 매니페스트를 읽을 수 있는 빌드로 롤백한다. 불가피하게 더 오래된 빌드로 돌아가야 한다면 **새 빌드에서 먼저 비활성화**한다. 그래야 원격 계정 저장처럼 활성 패키지만 읽는 경로가 503을 내지 않는다. 구 관리 목록과 `extensions list`는 비활성 행도 읽으므로 여전히 실패할 수 있다. DB 행을 수동으로 삭제하지 않는다.
