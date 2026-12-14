# 격리 환경에서 실제 연합 피어 확인

2026-11-19에 ARM64 호스트의 Docker에서 새 계정과 빈 데이터베이스로 확인했다. 합성 서명 테스트와 별도로 세 제품의 서버·워커·DB를 실제로 구동했다.

| 피어 | WebFinger와 actor 조회 | Follow 및 Accept | 공개 Create | 답글의 부모 연결 | 삭제 |
|---|---|---|---|---|---|
| GoToSocial 0.22.3 | 양방향 | 양방향 | 양방향 | 양방향 | 양방향 |
| Mastodon 4.7.5 | 양방향 | 양방향 | 양방향 | 양방향 | 양방향 |
| Misskey 2026.11.0 | 양방향 | 양방향 | 양방향 | 양방향 | 양방향 |

세 피어에서 만든 일반 글을 NyatiLake DB에서, NyatiLake에서 만든 글을 각 피어의 타임라인 또는 DB에서 확인했다. 답글은 양쪽 수신 DB의 부모 식별자까지 대조했다. GoToSocial의 잠긴 계정은 관리자가 아닌 해당 계정으로 팔로우 요청을 승인했다. HTTP 202만으로 배달·처리가 끝났다고 판정하지 않는다.

GoToSocial에서는 공개 리노트도 양방향으로 확인했다. GoToSocial의 reblog를 NyatiLake가 원문에 연결된 공유로 저장했고, unreblog 뒤에는 공유가 삭제됐다. NyatiLake가 GoToSocial 원문을 리노트하면 GoToSocial 계정의 게시물 목록에 reblog가 1개 생기고 취소하면 0개가 됐다. 양쪽 원문은 그대로 조회됐다. 빈 수신자 이력에서 출발한 이관 글도 확인했다. 예전 형태의 `/notes/{id}`와 `/@handle`은 HTML로 조회됐고 GoToSocial이 ActivityPub으로 조회·보관한 이관 글은 소유자가 삭제한 뒤 상대 API에서 404가 됐다. [삭제 수신자 재구성](../src/server/federation/imported_delete_recipients.sql)

Misskey와는 커스텀 이모지 반응 및 취소도 양방향으로 확인했다. Misskey 공개 이미지 첨부의 대체 텍스트, NyatiLake의 WebP 프록시와 반복 조회, Delete 직후 프록시의 HTTP 404를 확인했다. 격리 DB에 이관된 행과 같은 조건으로 Follow 및 Like의 수신 ID를 비운 뒤 실제 Misskey에서 두 작업을 취소했다. 내장 Follow·Like를 담은 Undo 수신 후 NyatiLake에서 관계·반응 행이 사라졌다.

격리된 Misskey 2026.11.0과 잠긴 두 계정의 Follow·Accept·Reject 및 승인 후 해제를 양방향으로 확인했다. Misskey가 Undo 안에서 처음 요청 ID와 다른 계정쌍 기반 ID를 사용하는 경우도 양쪽 관계가 사라졌다. WebFinger 계정 주소를 입력해 같은 원격 프로필을 열었다.

단일·복수 투표는 실제 Misskey에서 Question·기표·Update를 양방향으로 주고받아 양쪽 집계가 일치했다. 지정 수신자 글과 답글은 원래 상대만 읽었고 관계없는 합성 계정은 404였다. 자기 인용은 양방향으로 원문 카드가 표시됐고, 명시적으로 인용을 허용한 로컬 원문도 확인했다. 당시 인용 허가를 조회·교환할 수 없는 경우에는 일반 링크로 남겼다. 이 과거 실험은 이후 추가된 FEP-044f 요청·승인의 실제 피어 왕복을 검증하지 않는다. [Mastodon 인용 계약](https://docs.joinmastodon.org/spec/activitypub/#quote-posts-and-quote-controls)

2026-11-20 격리 환경에서 실제 Misskey와 가로형 GIF를 본문 안에 넣어 양방향으로 보냈다. NyatiLake에서 보낸 글은 Misskey API에 이모지 이름과 아이콘이 있었고, Misskey의 이미지 경로에서도 가로세로 512×48과 서로 다른 두 프레임을 확인했다. Misskey에서 보낸 HTML과 MFM 원문은 각각의 형식을 유지하면서 같은 출처의 NyatiLake 아이콘 주소로 GIF 원본을 읽었다. 새로 수신한 글과 이미 수신해 둔 HTML 글을 모두 열어 봤다.

2026-11-26 같은 4,918,043바이트 합성 PNG로 크기 상향을 확인했다. 격리 Misskey Drive는 같은 크기의 PNG를 HTTPS로 제공했다. Mastodon 4.7.5 미디어 처리기는 4,925,456바이트로 다시 저장했고 실제 가상 호스트의 GET이 `200 image/png`였다. 두 시험은 운영 덤프의 이미지나 계정을 사용하지 않았다.

격리된 실제 Mastodon 4.7.5에서 REST API로 `$[spin …]`이 포함된 공개 글을 작성하고 서명된 팔로우·수락 뒤 수신했다. 이 객체에는 HTML 본문이 있었고 원문 형식 메타데이터는 없었다. NyatiLake의 DB와 글 API는 `is_mfm=false`였고, SSR 본문에서도 괄호를 포함한 문자가 보였다. 신규 HTTPS 배달에는 아래 테스트 CA를 신뢰하는 동일 소스 빌드를 사용했고, 192망에 올린 표준 최적화 서버로도 이미 수신한 글을 다시 열어 API와 SSR 결과를 대조했다. 합성 피어로는 형식을 명시한 MFM의 효과, 명시적 HTML과 구형 원문 필드가 충돌하는 글, 구형 필드만 있는 글, 같은 이름의 Emoji 태그가 있는 HTML도 대조했다.

## 처음 보는 원문과 답글

2026-11-21에 외부 경로가 차단된 랩에서 NyatiLake가 팔로우하지 않는 새 Mastodon 계정으로 공개 글 두 개를 작성했다. 두 URI가 NyatiLake에 없음을 확인한 뒤, NyatiLake가 팔로우하는 Misskey 계정으로 첫 글을 리노트하고 둘째 글에 답글을 달았다. 수정 전에는 첫 원문과 리노트가 모두 없었고, 둘째 글의 답글만 부모 없이 도착했다.

수정 후 같은 순서를 새 계정과 새 글로 반복했다. NyatiLake가 원문 두 개를 보관했고 리노트·답글이 각각 맞는 원문에 연결됐다. 로그인한 홈에서 리노트 카드를 확인했다. 원문 조회로 홈에 추가된 독립 항목은 0개였다. 비로그인 글 API로 답글의 부모를 열고 그 부모의 답글 목록에서 같은 답글을 찾았다. 검사에 쓴 공개 글과 계정은 피어 API로 정리했다. [공개 원문 조회 결정](decisions/20261121-public-note-context.md)

## 공개 글의 공유 수신함

2026-11-21에 외부 경로가 차단된 Mastodon 4.7.5와 Misskey 2026.11.0에서 확인했다. 두 피어 계정이 NyatiLake의 로컬 계정을 팔로우한 상태에서 일반 게시 API로 공개 글을 작성했다. 각 actor가 알린 공유 수신함은 개인 수신함과 주소가 달랐다. NyatiLake에는 대상 계정 두 개와 공유 배달 두 건이 남았다. 서명된 최초 요청 두 건이 성공했고, 각 피어 DB에 같은 객체 URI를 가진 글이 한 건씩 생겼다. 랩에서는 테스트 도메인의 DNS와 CA를 사용했다. [배달 결정](decisions/20261121-public-follower-delivery.md)

같은 Mastodon 서버에 두 번째 합성 독자를 만들어 사용자용 API에서 팔로우·수락한 뒤 새로운 공개 글로 반복했다. 대상 계정 세 개에 대해 프록시가 실제로 받은 서명된 `POST /inbox`는 **Mastodon 한 번, Misskey 한 번**이었고 둘 다 2xx였다. Mastodon 두 독자의 `/api/v1/timelines/home`과 Misskey 독자의 `notes/timeline`에서 같은 글을 확인했다. 삭제도 두 피어에 반영됐고, 임시 계정과 관계를 정리한 뒤 기존 팔로우를 다시 확인했다.

## 제품 정보를 제공하지 않는 피어

NodeInfo를 제공하지 않는 루프백 피어가 WebFinger에서 `/directory?entry=84C`를 actor로 알렸다. actor 문서의 공개키 ID는 `/vault/K7?rev=two#public`, 수신함은 `/queue/dispatch?box=F2`였다. 핸들로 프로필을 찾아 팔로우하자 그 수신함에 서명된 Follow가 도착했다. 피어가 보낸 Accept와 서로 경로 규칙이 다른 공개 글 두 개를 수신했고, 홈에서 답글의 부모가 첫 글로 연결된 것을 확인했다.

팔로우 취소도 서명된 요청으로 확인했다. 피어가 처음 보낸 Follow ID를 그대로 참조한 경우와 계정 쌍 형태의 내장 Follow를 사용한 경우 모두, 바깥 Undo는 질의 문자열이 있는 임의 주소를 사용했다. 두 경우 모두 수신 후 팔로우 관계가 해제됐다. PostgreSQL 회귀 검사에서는 이전 Follow의 수신 기록이 남아 있으면 그 ID의 취소로 새 관계가 지워지지 않는지도 확인했다. [수신 처리와 회귀 검사](../src/server/federation/receive.rs)

## 독립 실행 환경

이미지와 실행 파일을 먼저 준비한다. 아래는 검증한 피어 이미지다.

| 피어 | Docker 이미지 |
|---|---|
| GoToSocial | `superseriousbusiness/gotosocial@sha256:3f36dcf14a4f2e5562122e4783117c48a219d67988f841181b5c2ecaa65d5581` |
| Mastodon | `ghcr.io/mastodon/mastodon@sha256:1cf98fb199f8cc1dcf4bb174095656bd5e19e99f29e935c2a838132083e1f609` |
| Misskey | `misskey/misskey@sha256:308f8f1980ae2e7d43209923190dcbbdbece428a0fb1c22060d3576d7bcd2d69` |

1. 폐기 가능한 PostgreSQL 18 컨테이너를 `--network none`으로 만든다. 모든 피어·의존 서비스·검증 클라이언트에 `--network container:<postgres-container>`를 사용한다. 포트를 호스트에 게시하지 않는다. 이 네임스페이스의 `/proc/net/route`에 외부 경로가 없는지 확인한다. 호스트의 개발 DB나 운영 덤프를 마운트하지 않는다.
2. 한 PostgreSQL 안에서 제품마다 별도 DB를 만들고, NyatiLake에는 전용 NATS JetStream·S3 호환 저장소를 연결한다. 서로 다른 NyatiLake origin을 구동할 때는 DB와 NATS도 나눈다. Mastodon과 Misskey는 Redis 7에서 서로 다른 DB·키를 사용한다.
3. NyatiLake는 `FEDERATION_ENABLED=true`와 아래의 정확한 `PUBLIC_URL`·`FEDERATION_TEST_ORIGINS`를 지정한다. 테스트 CA로 서버 인증서를 발급하고 URL의 호스트 또는 IP를 인증서 SAN에 넣는다. 격리 빌드는 아래 명령으로 시스템 신뢰 저장소를 사용하는 reqwest 기능을 켠다. 실행 이미지에 `libpq`와 빌드의 `public/` 디렉터리를 함께 두고 테스트 CA 인증서를 `SSL_CERT_FILE`로 지정한다. CA 개인 키는 서버에 배포하지 않는다.
4. NyatiLake의 `create-account`와 각 피어의 계정 생성 절차로 새 계정을 만든다. 테스트용 비밀번호·토큰·개인 키는 이 환경 안에만 둔다. 요청은 해당 피어의 루프백 주소로 보낸다.

```bash
cargo build --locked --no-default-features --features server,reqwest/rustls-tls-native-roots
```

| 페어 | NyatiLake PUBLIC_URL | FEDERATION_TEST_ORIGINS |
|---|---|---|
| GoToSocial | `http://127.0.0.1:18780` | `http://localhost:18781` |
| Mastodon과 Misskey | `https://127.0.0.1` | `https://localhost:18782,http://localhost:18783` |

- **GoToSocial**은 `GTS_HOST=localhost:18781`, `GTS_PROTOCOL=http`, `GTS_PORT=18781`, `GTS_DB_TYPE=sqlite`와 쓰기 가능한 DB·미디어 경로로 `server start`를 실행한다. 이 HTTP 실험에서는 전용 설정 `GTS_HTTP_CLIENT_INSECURE_OUTGOING=true`, `GTS_HTTP_CLIENT_ALLOW_IPS=127.0.0.1/32`를 썼다. `gotosocial admin account create`로 만든 계정이 표준 OAuth authorization-code 흐름으로 앱에 권한을 부여한다.
- **Mastodon**은 `LOCAL_DOMAIN=localhost:18782`와 전용 DB·Redis·암호화 키를 설정하고 `bundle exec rails db:prepare`, `bundle exec puma -C config/puma.rb`, `bundle exec sidekiq`를 각각 실행한다. nginx가 루프백 18782에서 TLS를 종료하고 내부 Puma 포트에 원래 Host와 `X-Forwarded-Proto: https`를 전달한다. `ALLOWED_PRIVATE_ADDRESSES`에는 이 네임스페이스의 루프백만 지정한다. 웹과 워커 양쪽에서 테스트 CA를 신뢰하게 한다. `bin/tootctl accounts create`에 `--confirmed --approve`를 주고 합성 메일 도메인의 A·MX는 실험실 DNS에서 응답한다.
- **Misskey**는 `.config/default.yml`에 `url: http://localhost:18783`, `port: 18783`, 전용 DB·Redis·Redis prefix와 `allowedPrivateNetworks`에 루프백만 설정한다. 이미지 기본 명령이 마이그레이션과 서버·워커를 실행한다. `NODE_EXTRA_CA_CERTS`로 NyatiLake의 실험실 CA를 신뢰하게 한다. 새 DB의 최초 관리자 계정을 만들고 관리 API로 연합을 활성화한다.
- TLS 페어의 NyatiLake 앞에도 nginx를 두고 `https://127.0.0.1`에서 같은 방식으로 요청을 전달한다. 공개 actor GET에서 제시하는 인스턴스 키와 개인의 게시·팔로우 전달 키를 별도로 검증한다. [인스턴스 actor](../src/server/federation/instance.rs) · [서명](../src/server/federation/signature.rs)

아래 세 문단은 수신자별 파일 증명을 사용하던 이전 버전의 검증 결과다. 현재 [파일 조회 원칙](../CORE_PRINCIPLES.md#미디어-조회)에서는 익명 파일 요청을 허용한다.

실제 Misskey의 원격 프로필 캐시에 아바타 교체·배너 설정·제거가 반영됐다. 별도 합성 수신함에서 오프라인 복원 후 프로필 재발행도 확인했다. 실제 Misskey에서 팔로워 전용 글과 지정 수신자 글의 첨부 바이트와 범위 응답을 확인했다. 익명 웹 읽기와 차단·팔로우 해제·삭제 후의 수신자 링크 요청은 404였다. Misskey가 원격 파일을 자체 저장하도록 설정한 경우 차단 후에도 그 서버의 사본은 남았다.

Misskey에서 민감한 PNG를 첨부해 지정 수신자에게 보냈다. 수신자의 Firefox에서 이미지가 기본으로 접혔고, 펼치면 NyatiLake의 같은 출처에서 이미지를 읽었다. 익명·다른 계정과 원문 삭제 후의 요청은 404였다.

별도의 합성 ActivityPub 피어에서 애니메이션·영상·음성 10개 형식의 전체 바이트, HEAD와 범위 응답을 대조했다. Firefox에서 10개 모두 로컬 첨부 주소를 사용했고 WebM·Ogg는 재생 메타데이터까지 읽었다. 합성 피어에서 팔로워·지정 첨부의 개별 수신자 서명을 대조했고 다른 출처의 CDN에는 사용자 서명이 전송되지 않았다.

## 확인 순서

1. 양쪽에서 `GET /.well-known/webfinger?resource=acct:<사용자>@<호스트>` 응답의 `rel=self`를 찾는다. NyatiLake에 로그인하고 세션 쿠키와 `PUBLIC_URL`과 일치하는 Origin으로 자체 API를 호출한다. `POST /api/relationships/resolve`에 상대 actor URL을 보내 반환한 계정 ID를 보관한다. GoToSocial은 일반 actor 문서 조회에 HTTP 서명을 요구한다. [자체 API](api.md)
2. NyatiLake의 `POST /api/follow`와 상대 제품의 계정 찾기·팔로우로 서로 요청을 보낸다. GoToSocial은 `/api/v2/search`와 `/api/v1/accounts/{id}/follow`, 잠긴 계정은 `/api/v1/follow_requests/{id}/authorize`를 사용한다. Mastodon에서는 로컬 사용자로 `ResolveAccountService`와 `FollowService`, Misskey에서는 `/api/ap/show`와 `/api/following/create`를 사용했다. 양방향 Follow에 대응하는 Accept 처리 후 각 제품에서 팔로우가 확정됐는지 확인한다.
3. 각 제품에서 서로 다른 표식이 담긴 공개 글을 하나씩 작성한다. NyatiLake는 `POST /api/notes`, GoToSocial은 `POST /api/v1/statuses`, Mastodon은 `PostStatusService`, Misskey는 `POST /api/notes/create`를 사용했다. 상대가 작성한 글에 답글을 달고 수신 측에서 본문·작성자와 원래 부모를 확인한다. 그 답글만 삭제한 뒤 상대 API에서 같은 ID가 조회되지 않거나 상대 DB에서 삭제 처리됐는지 확인한다.
4. NyatiLake DB의 다음 조회로 수신한 원본 ID와 처리 상태를 확인한다. 로컬 테스트 자료만 집계하고 원문·키·토큰은 기록하지 않는다.

```sql
SELECT state, count(*) FROM federation_follows GROUP BY state;
SELECT activity->>'type', count(*), count(delivered_at), count(failed_at)
FROM federation_deliveries GROUP BY activity->>'type';
SELECT a.host, n.is_mfm, (n.reply_to IS NOT NULL) AS reply,
       (n.deleted_at IS NOT NULL) AS deleted, count(*)
FROM notes n JOIN accounts a ON a.id = n.author_id
GROUP BY a.host, n.is_mfm, reply, deleted;
```

별도의 빈 PostgreSQL 18에서 합성 도메인으로 도메인 차단·사일런스의 정확 일치 및 하위 도메인, 이름 끝부분만 비슷한 별개 도메인, 호스트별 송신 정지, 지정 목록 모드와 연합 전체 중단을 대조했다. [인스턴스 정책](../migrations/2026-11-19-000072_instance_policies/up.sql) · [Misskey 설정 이관](../scripts/import-misskey/instances.sql)

운영 덤프 이관, 기존 도메인의 실제 배포 전환, 외부 인터넷 전달과 부하 측정은 이 실험의 검증 범위 밖이다. [운영 전환](cutover.md)
