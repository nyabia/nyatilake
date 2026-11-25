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
    echo 'RIVER_REMOTE_MEDIA_PROXY=false'
    for name in DB_ROOT_PASSWORD DB_PASSWORD S3_ROOT_PASSWORD S3_APP_PASSWORD; do
      echo "RIVER_${name}=$(openssl rand -hex 32)"
    done
  } > .env.river
)
dc() { docker compose --env-file .env.river -f deploy/compose.yaml "$@"; }
dc config --quiet
dc up -d --wait
```

이미지에는 같은 빌드에서 나온 최적화 서버와 브라우저 자산이 들어간다. 첫 빌드는 Rust·Dioxus와 의존성을 내려받아 두 대상을 컴파일한다. 자원이 작은 운영 호스트에는 같은 CPU 아키텍처의 빌드 호스트에서 만든 이미지를 옮겨도 된다. 호스트 포트가 사용 중이면 `.env.river`에서 `RIVER_PORT`를 바꾸고 프록시 대상에도 반영한다. 비밀번호 파일은 처음 한 번 생성하고 볼륨과 함께 보관한다. PostgreSQL 최초 초기화에서 만든 앱 계정은 이 DB를 소유한다. Silo의 앱 계정은 첨부 버킷 하나에 접근한다.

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
4. 원격 미디어는 `RIVER_REMOTE_MEDIA_PROXY`로 서버의 취급을 고른다. 기본(`false`)에서는 서버가 원격 첨부와 원격 계정의 프로필 사진·배너 바이트를 가져오지도 내보내지도 않으며, 원격 첨부 경로는 이전에 정화 사본이 남아 있었는지와 무관하게 404로 응답한다. 공개·홈 글의 첨부와 프로필 이미지는 검증된 원격 공개 HTTPS 주소를 그대로 보여주며 브라우저가 직접 요청하므로 열람자의 IP 주소가 상대 서버에 보인다. 이미지는 referrer 없이 요청하므로 페이지 출처는 노출되지 않는다. 팔로워·지정 수신자 글의 첨부는 주소에 수신 자격이 담길 수 있어 열람 정보를 더 노출하지 않도록 사용 불가 자리 표시로 남고, 그 글의 첨부까지 보여 주려면 프록시를 켜는 쪽을 선택한다. `true`로 바꾸고 `dc up -d --wait`를 실행하면 서버가 원격 바이트를 가져와 형식·크기를 검증한 뒤 정적 램스터는 축소·재인코딩(WebP)하여 표시하고, 검증된 움직이는 이미지와 영상·음성은 원본대로 내보낸다. 이미 적용되던 열람 권한 확인과 공개·홈 글의 개수·용량 상한 캐시 그대로이며, 프로필 사진·배너는 서버 쪽 객체 저장 없이 요청마다 전달한다. 로컬 첨부 업로드와 비공개 글 첨부 배달(`/ap/media`), 기존 미디어 주소, 기존 본문·리액션 이모지와 사이트 아이콘 경로는 이 선택과 무관하다. [대기열·재시도·이미지 장애 해석](queue-monitoring.md)

## 로그와 업데이트

```bash
dc logs --since=15m --timestamps app nats
dc exec -T postgres psql -XAtq -v ON_ERROR_STOP=1 -U nyatilake -d nyatilake < scripts/monitor/queues.sql
dc exec -T nats wget -qO- 'http://127.0.0.1:8222/jsz?accounts=true&streams=true&consumers=true' |
  python3 scripts/monitor/jetstream.py
```

Compose는 서비스당 로그를 10 MiB씩 3개까지 회전한다. 기본 로그 수준은 `info`이며 Dioxus의 파일 업로드 요청 덤프는 제외한다. `.env.river`의 `RIVER_LOG`로 필터를 조정한다. 장기 보관과 알림은 호스트의 로그 수집기에 연결한다. 연합이 꺼져 있으면 발송 스트림이 비어 있을 수 있다. [대기열·재시도·이미지 장애 해석](queue-monitoring.md)

버전을 올릴 때는 쓰기를 멈춘 시점의 PostgreSQL·객체 저장소·JetStream 상태와 비밀 설정, 직전 이미지 태그를 함께 보관한다. 새 커밋에서 다른 태그로 이미지를 빌드하고 `.env.river`의 `RIVER_IMAGE`를 바꾼 뒤 `dc up -d --wait`로 적용한다. 서버는 시작할 때 DB 마이그레이션을 실행한다. 스키마가 바뀐 버전을 되돌릴 때는 이전 이미지와 호환되는 데이터 백업도 필요하다. `dc down`은 서비스를 내리고 볼륨을 유지한다.
