# 새 도메인에서 NyatiLake 시험 운영하기

`social.example`에서 빈 인스턴스를 시작하는 단일 호스트 예다. 한 앱 프로세스가 웹과 워커를 함께 실행하고 PostgreSQL 18, NATS JetStream, Silo가 각각 이름 있는 볼륨에 상태를 보관한다. 앱의 HTTP 포트만 호스트 루프백에 열린다. 준비물은 Linux amd64 또는 arm64의 Docker와 Compose v2, 공개할 도메인의 DNS·HTTPS 리버스 프록시다. [Dockerfile](../Dockerfile) · [시험용 Compose](../deploy/compose.yaml)

## 처음 띄우기

저장소 루트에서 Bash로 실행한다. 운영할 도메인을 처음부터 `RIVER_PUBLIC_URL`에 지정한다. 이 주소로 만든 계정과 글에는 해당 도메인이 연합 식별자의 일부로 남는다. 새 인스턴스는 빈 DB와 버킷을 사용한다. 기존 인스턴스를 같은 도메인에서 교체할 때에는 [별도의 이관 절차](cutover.md)를 따른다.

```bash
image=nyatilake:river-$(git rev-parse --short HEAD)
docker build -t "$image" .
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

외부 S3/R2를 쓸 때는 하나의 `RIVER_S3_BUCKET`과 `RIVER_S3_REGION`(R2: `auto`), `RIVER_S3_ENDPOINT`, `RIVER_S3_ACCESS_KEY_ID`, `RIVER_S3_SECRET_ACCESS_KEY`를 설정한다. 이 엔드포인트는 앱의 읽기·쓰기용이다. 웹이나 연합에서 공개 파일의 직접 읽기를 제공하려면 **같은 버킷**의 익명 GET 주소를 `RIVER_S3_PUBLIC_BASE_URL`에 설정한다. R2 공개 도메인이라면 예를 들어 `https://media.example.org`, 경로 방식 S3라면 `https://objects.example.org/nyatilake`다. 기본 URL은 버킷 루트까지이며 `S3_PREFIX`는 앱이 객체 키 앞에 붙인다.

첫 웹 가입자가 이 서버의 관리자가 된다. 처음에는 HTTPS 프록시 접근을 운영자에게만 열고, 설정한 도메인의 공개 홈에서 **첫 관리자 계정 만들기**를 선택한다. 가입을 마치면 초기 설정이 끝나고 일반 공개 가입은 닫혀 있다.

CLI로 먼저 관리자를 만들 수도 있다. 아래 명령은 Bash 프롬프트에서 입력한 비밀번호를 CLI 프로세스에 전달한다. 비밀번호는 12자 이상이다.

```bash
read -rsp '첫 관리자 비밀번호: ' NYATILAKE_ACCOUNT_PASSWORD && echo
export NYATILAKE_ACCOUNT_PASSWORD
dc exec -T -e NYATILAKE_ACCOUNT_PASSWORD app /app/server create-account admin --admin
unset NYATILAKE_ACCOUNT_PASSWORD
```

## 브라우저에서 확인하기

호스트의 HTTPS 프록시에서 해당 도메인을 `127.0.0.1:8080`으로 연결하고 원래 Host와 요청 경로를 보존한다. `/api/stream`의 SSE 응답은 버퍼링을 끄고 연결을 유지하며, 프록시의 본문 크기 제한은 원하는 앱 업로드 한도에 맞춘다. 기본 앱 한도는 12 MiB다. 공개 HTTPS 주소로 다음 흐름을 확인한다.

1. 서버 소개에서 로그인한 뒤 `/admin`에서 이름·소개를 저장한다. 가입은 처음에 닫혀 있다. ‘누구나 이 서버에 계정 만들기 허용’을 켜고 저장한다.
2. 별도 브라우저의 서버 소개에서 ‘계정 만들기’로 일반 회원을 만든다. 사진 한 장을 첨부해 공개 글을 쓰고 다른 브라우저에서 글과 사진을 확인한다. 관리자가 가입을 다시 닫으면 홈에서 가입 버튼이 사라지고 기존 회원은 계속 로그인할 수 있다. 소수만 받을 때는 공개 가입을 닫아 둔 채 ‘서버 관리 → 초대 링크’에서 사용 한도를 정해 발급한다. 초대 주소는 발급 직후 복사한다. 같은 화면에서 사용 횟수를 확인하거나 링크를 폐기할 수 있다. 가입한 회원은 ‘서버 관리 → 회원 목록’에서 찾는다.
3. 실제 원격 서버와 시험할 때 `.env.river`에 `RIVER_FEDERATION_ENABLED=true`를 저장하고 `dc up -d --wait`를 실행한다. 공개 HTTPS에서 새로 쓴 글로 팔로우·글·답글을 양쪽 계정에서 확인한다. 피어가 실제로 읽는 WebFinger·actor·inbox도 같은 도메인으로 프록시해야 한다. [격리된 제품별 검증 범위](federation-testing.md)
4. 기본 배포처럼 공개 기본 URL을 비워 두면 앱이 파일을 전달한다. 공개 기본 URL을 설정한 뒤에는 공개 글에 올린 이미지와 원격 글의 이미지를 각각 비로그인 창에서 연다. 둘 다 같은 버킷의 해당 객체가 서명 쿼리 없이 열려야 한다. **버킷 전체를 공개하면 앱이 비공개 글의 URL을 발급하지 않더라도, 객체 키를 아는 사람은 저장소에서 직접 읽을 수 있다.** ACL과 CDN 접근 정책은 운영자가 관리하며 앱은 이를 바꾸지 않는다.

## 로그와 업데이트

```bash
dc logs --since=15m --timestamps app nats
dc exec -T postgres psql -XAtq -v ON_ERROR_STOP=1 -U nyatilake -d nyatilake < scripts/monitor/queues.sql
dc exec -T nats wget -qO- 'http://127.0.0.1:8222/jsz?accounts=true&streams=true&consumers=true' |
  python3 scripts/monitor/jetstream.py
```

Compose는 서비스당 로그를 10 MiB씩 3개까지 회전한다. 기본 로그 수준은 `info`이며 Dioxus의 파일 업로드 요청 덤프는 제외한다. `.env.river`의 `RIVER_LOG`로 필터를 조정한다. 장기 보관과 알림은 호스트의 로그 수집기에 연결한다. 연합이 꺼져 있으면 발송 스트림이 비어 있을 수 있다. [대기열·재시도·이미지 장애 해석](queue-monitoring.md)

버전을 올릴 때는 쓰기를 멈춘 시점의 PostgreSQL·객체 저장소·JetStream 상태와 비밀 설정, 직전 이미지 태그를 함께 보관한다. 새 커밋에서 다른 태그로 이미지를 빌드하고 `.env.river`의 `RIVER_IMAGE`를 바꾼 뒤 `dc up -d --wait`로 적용한다. 서버는 시작할 때 DB 마이그레이션을 실행한다. 스키마가 바뀐 버전을 되돌릴 때는 이전 이미지와 호환되는 데이터 백업도 필요하다. `dc down`은 서비스를 내리고 볼륨을 유지한다.
