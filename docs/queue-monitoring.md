# 발송과 실시간 큐 관측

공개 글 하나가 여러 원격 수신함으로 전달된다. PostgreSQL의 발송 건수는 **ActivityPub 활동 하나와 수신함 하나의 조합**을 센다. 같은 발신자가 같은 수신함으로 보낸 선행 작업이 남으면 다음 발송이 기다린다. JetStream에는 실행할 작업이 넘어온 뒤 워커가 처리를 확인할 때까지 토큰이 남는다. 두 값을 함께 보면 지연이 어느 단계에서 시작됐는지 알 수 있다. [발송 워커](../src/server/federation/delivery.rs)

## PostgreSQL

운영 DB에 읽기 권한이 있는 계정으로 저장소 루트에서 실행한다. PostgreSQL 18용 조회이며 읽기 전용 트랜잭션과 5초 실행 제한을 사용한다. [조회 SQL](../scripts/monitor/queues.sql)

```sh
psql -XAtq -v ON_ERROR_STOP=1 -d "$DATABASE_URL" -f scripts/monitor/queues.sql
```

| 필드 | 의미 |
|---|---|
| `federation.pending` | 성공·최종 실패가 기록되기 전의 발송. 대기 중인 후속 작업과 실행 중인 작업을 포함한다. |
| `federation.retrying` | 마지막 시도가 실패한 뒤 여전히 남은 발송. |
| `federation.leased` | 워커의 실행 임대가 유효한 발송. 재시도 중인 작업은 두 값에 함께 잡힐 수 있다. |
| `federation.oldest_seconds`, `unknown_age` | 가장 오래된 발송을 처음 적재한 뒤의 초. UUIDv7에 시각이 있는 행으로 계산한다. 시각을 모르는 행은 `unknown_age`로 따로 세며, 계산할 수 있는 행이 없으면 시간은 `null`이다. |
| `failed_last_hour`, `cancelled_last_hour` | 최근 1시간에 최종 실패 처리된 발송과 그중 수신 자격 상실로 취소된 발송. |
| `live.pending`, `live.oldest_seconds` | 앱 변경을 기록한 outbox에서 JetStream 발행을 확인하기 전인 건수와 가장 오래된 건의 경과 초. |

## JetStream

프로젝트의 개발 Compose는 NATS 관리 포트를 호스트의 루프백에 연다. 운영에서는 관리망에서 해당 서버의 관리 주소를 사용한다. 명령은 두 작업 스트림과 실시간 복구용 KV의 상태를 출력한다. 여러 NATS 계정에서 같은 이름의 스트림을 운영하면 URL의 `accounts=true`를 `acc=계정`으로 바꿔 한 계정을 지정한다. [관리 출력 필터](../scripts/monitor/jetstream.py) · [Compose 설정](../docker-compose.yml) · [NATS 관리 포트](https://docs.nats.io/learn/monitoring/monitoring-endpoints)

```sh
curl --max-time 5 -fsS 'http://127.0.0.1:8222/jsz?accounts=true&streams=true&consumers=true' |
  python3 scripts/monitor/jetstream.py
```

`NYATILAKE_JOBS`의 `effects`는 실시간 변경을 처리하고, `NYATILAKE_FEDERATION`의 `deliveries`는 연합 발송을 실행한다. 출력의 빈 배열은 조회 범위에 해당 스트림이 없다는 뜻이다. 스트림이 있는데 지속 소비자가 아직 생성되지 않았으면 `consumer`가 `null`이다.

`KV_NYATILAKE_RUNTIME`에는 마지막 실시간 변경이 남는다. 첫 변경을 기록한 뒤에는 `retained`가 1이고, 새 변경이 생길 때마다 `revision`과 `updated_at`이 갱신된다.

| 필드 | 의미 |
|---|---|
| `messages`, `bytes`, `oldest_message_at` | 스트림에 남은 메시지 수와 크기, 가장 오래된 메시지의 적재 시각. 빈 스트림의 시각은 `null`이다. |
| `consumer.pending`, `consumer.awaiting_ack` | 소비자에게 아직 전달되지 않은 메시지와 전달한 뒤 ACK를 기다리는 메시지. |
| `consumer.waiting_pulls` | 워커가 다음 메시지를 받으려고 보내 둔 pull 요청 수. |
| `consumer.redelivered` | NATS가 이 소비자에게 재전달한 뒤 추적 중인 메시지 수. 원격 서버의 HTTP 재시도는 PostgreSQL의 `federation.retrying`에서 확인한다. |

## 복구 확인

장애 전부터 같은 간격으로 두 출력을 시각과 함께 기록한다. 원격 피어가 돌아온 시각부터 발송 대기열이 장애 전 수준으로 돌아온 첫 표본까지가 관측한 소진 시간이다. 표본 사이에 끝난 작업은 다음 조회에서 확인된다. 최종 실패 처리도 대기열을 줄이므로 같은 구간의 `failed_last_hour`와 취소 건수 변화를 함께 본다. 장시간의 누적 실패는 각 작업의 종료 시각으로 집계한다.

JetStream에서 남은 토큰이 0이어도 PostgreSQL에 재시도 시각이나 선행 발송을 기다리는 작업이 있을 수 있다. JetStream의 `consumer.pending`이 남은 채 `waiting_pulls`와 `awaiting_ack`가 여러 표본에 걸쳐 모두 0이면 워커의 수신 루프와 연결 로그를 살핀다. `live.pending`은 줄었는데 `NYATILAKE_JOBS`의 `awaiting_ack`와 최고령이 함께 증가하면 실시간 워커의 처리를 확인한다. [실시간 이벤트 처리](../src/server/events.rs)

## 서버 로그

웹과 워커를 같은 프로세스에서 실행하는 기본 `all`이면 그 프로세스의 표준 출력을 본다. `NYATILAKE_ROLE=web`과 `worker`로 나누면 웹과 별도로 워커의 표준 출력도 수집한다. Dioxus 기본 로거는 릴리스에서 `info`, 개발 빌드에서 `debug` 수준을 기본으로 사용하고 `RUST_LOG`를 읽는다. 경고 위주로 보려면 서비스 환경에 `RUST_LOG=warn`을 지정한다. 시작 명령의 설정 오류는 표준 오류에 나온다. systemd로 실행 중이라면 각 실제 유닛에 대해 `journalctl -u <유닛> --since '15 minutes ago'`를 사용한다. [프로세스 시작](../src/server/mod.rs) · [실행 역할](../src/server/config.rs)

| 로그 메시지 | 확인할 지점 |
|---|---|
| `federation delivery reconnecting`, `federation handoff will retry` | 연합 워커의 NATS 연결·소비자 설정, PostgreSQL에서 JetStream으로 넘기는 과정. `federation.pending`과 `deliveries`를 함께 본다. |
| `federation delivery attempt will be recovered` | 발송 작업에서 실행·결과 확정·ACK 중 오류 또는 제한 시간 초과. 재전달과 임대 만료 뒤에 다시 처리한다. 개별 원격 HTTP 응답 분류는 PostgreSQL의 `last_error`에 저장된다. |
| `Outbox publish unconfirmed; retrying`, `Outbox delivery delayed; retrying` | 각각 실시간 outbox의 JetStream 발행 확인 실패와 DB 트랜잭션 실패. 확인된 발행분은 기록하고, 확인하지 못한 발행분은 다음 배치에서 다시 시도한다. 발행 확인이 연속으로 실패하면 해당 경고는 프로세스마다 최소 30초 간격으로 기록한다. |
| `Attachment object deletion failed; retrying`, `Attachment cleanup will retry` | 첫 메시지는 작업 큐에 실린 첨부 객체의 삭제 실패, 두 번째는 미게시 첨부·캐시 등을 정리하는 주기 작업 실패다. S3와 PostgreSQL 상태를 확인한다. |
| `Remote attachment cache write failed` | 원격 첨부 바이트를 받았지만 캐시 저장 과정에서 오류가 났다. 읽기 권한이 유지되면 현재 요청에는 받은 바이트를 그대로 내보낸다. |

[연합 워커](../src/server/federation/delivery.rs) · [실시간·정리 워커](../src/server/events.rs) · [원격 첨부](../src/server/federation/attachments.rs)

## 연합 발송과 수신

- 발송 성공은 HTTP 2xx다. 408·429 이외의 4xx는 즉시 최종 실패로 확정한다. 408·429·5xx 등 나머지 비성공 상태와 전송 오류는 정상적으로 실패 결과를 기록할 수 있을 때 2초부터 지수 간격으로 다시 시도한다. 간격 상한은 2,048초다. **첫 실행을 포함한 16번째 실패**에서 종료한다. 실행에 들어갔지만 워커가 죽거나 DB 결과 기록이 실패하면 임대로 복구하며, 그 경우 시도 카운트가 16을 넘을 수 있다. 현재 수신 자격을 잃으면 발송을 취소한다. 종료된 선행 작업은 같은 발신자와 수신함 조합의 후속 작업을 풀어 준다. [발송 결과와 수신 자격](../src/server/federation/delivery.rs)
- 대기 건수와 최고령이 여러 표본 연속으로 증가하면 워커가 실행 중인지와 PostgreSQL·NATS 연결을 먼저 확인한다. `federation.retrying`과 HTTP 상태 집계가 늘면 원격 응답이나 연결 문제를 확인하고 `next_attempt_at`이 지나 새 시도가 진행되는지 본다. 예를 들어 종료 원인만 확인하려면 아래 조회를 쓴다. 성공·최종 실패의 보관 기간은 7일이다. 최종 실패를 다시 넣는 관리자 UI·CLI는 없다. 기존 DB 행을 리셋하면 같은 활동이 중복되거나 후속 활동보다 늦게 도착할 수 있으므로, 장애 확인 중에는 큐 토큰 삭제나 DB 직접 수정 대신 읽기 전용 조회를 사용한다. [조회 SQL](../scripts/monitor/queues.sql) · [발송·정리](../src/server/federation/delivery.rs)
- 연합 수신 중 서명 확인이나 참고 객체에 필요한 원격 문서는 요청 안에서 가져온다. 일시적 조회·처리 실패나 동시 요청 한도 초과는 503, 수신 처리 시간 초과는 408, 검증 등 그 외 처리 실패는 400으로 응답한다. 503·408 뒤 실제 재전송 횟수와 주기는 보낸 서버에 달려 있다. 수신 실패 자체를 로컬 큐에서 다시 실행하는 절차는 없다. 수신 문제는 프록시 등의 상태 코드 집계로 확인한다. [수신 처리](../src/server/federation/inbox.rs) · [원격 문서 조회](../src/server/federation/fetch.rs)

```sql
BEGIN READ ONLY;
SET LOCAL statement_timeout = '5s';
SELECT last_error, count(*) AS failures
FROM federation_deliveries
WHERE failed_at >= now() - interval '1 hour'
GROUP BY last_error
ORDER BY failures DESC;
COMMIT;
```

## 이미지가 보이지 않을 때

브라우저 네트워크 탭에서 실패 경로와 HTTP 상태를 확인한다. 원격 첨부·이모지의 요청별 다운로드 실패는 서버 작업 큐나 별도 오류 로그에 남지 않는다. 운영 기록에는 경로 유형, 상태, 발생 시각을 남긴다. 비공개 글의 첨부 주소·인증 정보·요청 본문은 공유하지 않는다.

| 경로·조작 | 다시 시도하는 방법과 범위 |
|---|---|
| 원격 글 첨부 `/remote-media/…` | 프록시 켬(`RIVER_REMOTE_MEDIA_PROXY=true`)에서는 공용 캐시를 읽을 수 없으면 현재 요청에서 원격 바이트를 한 번 가져온다. 다운로드나 형식·크기 검증에 실패하면 요청이 끝나며, 원인이 해소된 뒤 같은 열람 권한으로 새로 요청하면 다시 가져온다. 404는 열람 권한·정책이나 제한 첨부의 원격 거부일 수 있고, 502는 원격 다운로드 실패·잘못된 응답일 수 있으며, 503은 동시 처리 한도나 내부 의존성 문제일 수 있다. 캐시는 공개·홈 글에만 적용하고 128건·512MiB에 도달하면 새로 저장하지 않는다. 삭제되거나 예약 후 하루가 지난 캐시 객체는 주기 작업이 정리한다. 프록시 기본(꺼짐)에서는 서버가 원격 첨부 바이트를 내보내지 않으므로 정화 사본의 유무와 무관하게 이 경로가 매 요청 404로 응답하고, 글에는 원격 주소 직접 보기(실패 원인은 원격 측)나 사용 불가 자리 표시만 남으므로 설정과 함께 확인한다. [원격 첨부 코드](../src/server/federation/attachments.rs) |
| 원격 계정 프로필 사진·배너 `/profile-media/…` | 프록시 켬에서만 열리는 경로다. 요청마다 보관된 원격 주소를 검증한 뒤 원격에서 받고, 성공 응답에는 `private, max-age=3600`과 `Vary: Cookie`를 붙인다. 계정이나 이미지가 없거나 주소 검증·정책에서 거부되면 404, 동시 획득 대기 초과나 서버 내부 의존성 오류는 503이다. 서버 쪽 객체 저장이나 별도 저장·재시도 작업은 없으므로 원격 상태가 돌아온 뒤 새 요청으로 확인한다. 프록시 끔에서는 이 경로를 쓰지 않고 원격 주소를 직접 보여 준다(IP는 노출되며 이미지는 referrer 없이 요청된다). [원격 계정 저장](../src/server/federation/actor.rs) |
| 원격 리액션 이모지 `/remote-emoji-icons/…`, 원격 글 본문 이모지 `/remote-note-emoji-icons/…` | 두 경로 모두 요청할 때 원격 이미지 1개를 최대 2MiB까지 가져온다. 리액션의 성공 응답에는 1시간 HTTP 캐시, 본문 이모지에는 `private, no-store`를 적용한다. 별도 저장·재시도 작업은 없으므로 원격 상태가 돌아온 뒤 새 요청으로 확인한다. [리액션 이모지](../src/server/emojis.rs) · [본문 이모지](../src/server/emojis/body.rs) |
| 원격 서버 아이콘 `/site-icons/…` | 읽기 경로는 PostgreSQL에 저장한 아이콘을 읽는다. 아이콘을 확보하기 전에는 대체 아이콘을 표시하며, 저장한 서버 이름이 없으면 호스트 이름을 쓴다. 워커가 사이트 정보 조회를 시작할 때 기본 재등록 시각을 하루 뒤로 미루고, 이름이나 아이콘 중 하나라도 저장하면 7일 뒤로 미룬다. 해당 시각이 지나고 원격 계정 정보가 다시 저장될 때 사이트 조회가 대기열에 오른다. [사이트 정보 워커](../src/server/federation/site_profile.rs) · [원격 계정 저장](../src/server/federation/actor.rs) |
| 로컬 첨부 업로드·`/media/…` 읽기 | 각각의 업로드 요청에서 이미지를 검증하고 저장을 한 번 실행하며, 저장에 60초 제한이 있다. 시간 초과·저장 실패가 반복되면 S3 연결·권한·용량을 확인한 다음 같은 파일을 다시 올린다. 실패한 업로드의 DB 예약은 즉시 정리 대상으로 넘기거나 24시간 후 미게시 첨부 정리에서 회수한다. 게시한 파일을 읽는 데 실패하면 404로 보일 수 있으므로 권한·메타데이터와 S3를 함께 확인한다. [로컬 첨부](../src/server/media.rs) |
| 미게시·삭제 첨부 정리 | 정리 작업은 매 실행 뒤 5초 대기한다. 내구성 있는 `media.delete` 작업은 삭제 성공 뒤 ACK하며, 삭제 오류나 ACK 유실이면 JetStream이 미확인 작업을 다시 전달한다. 자동 종료 횟수 제한은 없다. 반복 실패 시 S3를 먼저 복구하고 `effects.awaiting_ack`와 최고령이 줄어드는지 확인한다. [첨부 정리](../src/server/media.rs) · [작업 소비자](../src/server/events.rs) |
| 이관 파일 | 원본과 대상 파일을 확인한 뒤 기존 이관 CLI를 다시 실행할 수 있다. [첨부 이관 확인과 재실행](cutover-media.md) |
