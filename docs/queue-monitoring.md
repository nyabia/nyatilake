# 발송과 실시간 큐 관측

공개 글 하나가 여러 원격 수신함으로 전달된다. PostgreSQL의 발송 건수는 **ActivityPub 활동 하나와 수신함 하나의 조합**을 센다. 같은 발신자가 같은 수신함으로 보낸 선행 작업이 남으면 다음 발송이 기다린다. JetStream에는 실행할 작업이 넘어온 뒤 워커가 처리를 확인할 때까지 토큰이 남는다. 두 값을 함께 보면 지연이 어느 단계에서 시작됐는지 알 수 있다. [발송 워커](../src/server/federation/delivery/mod.rs)

관리자 계정으로 `/admin/monitoring`의 **작업 큐**를 연다. **연합 발송**과 **실시간·후속 작업**은 따로 본다. 최종 실패나 재시도 신호가 있으면 **발송 오류 보기**로 해당 작업을 살핀다. 기한이 지난 발송이나 실시간 이벤트가 5분 이상 남았거나, JetStream 전달 대기 중 수신·ACK 신호가 없다면 워커 로그와 **연결·소비자 상세**를 확인한다. 한 번의 조회에서 특이 신호가 없다고 해서 워커와 상대 서버 전체가 정상임을 보장하지는 않는다.

그래프는 최근 2시간의 실제 표본을 그린다. `all` 또는 `worker`가 약 2분마다 PostgreSQL과 두 JetStream 소비자를 관측하고, 작업 큐 화면을 열어 둔 동안에도 약 2분마다 새 기록을 읽는다. 브라우저를 닫아도 수집은 계속되며 PostgreSQL에 24시간 보관된다. 첫 수집 전에는 표본 없음, 수집이 끊긴 구간은 빈칸, 확인한 0건은 기준선으로 표시한다. 그래프에 마우스를 올리거나 **표본값을 표로 보기**를 열면 시각과 건수를 확인할 수 있다. 최근 1시간 최종 실패는 각 표본을 기준으로 계산한 값이므로 여러 표본을 더하지 않는다.

**연결·소비자 상세**에서 NATS 연결 상태, 스트림 이름과 소비자별 수치를 확인한다. 수신 대기 요청 1건은 워커가 다음 작업을 요청했다는 뜻이지, 작업이 1건 쌓였거나 워커가 정확히 1개라는 뜻이 아니다. PostgreSQL 미완료 발송 건수에 재시도와 실행 임대가 포함되므로 합산하지 않는다. 오류 목록의 **다시 예약**은 조건을 충족한 발송에만 적용하며 JetStream의 작업이나 토큰을 직접 바꾸지 않는다. 지원 요청에는 화면의 진단을 복사해서 쓴다. 개별 수신자, 활동 본문, 원격 오류 원문은 포함하지 않는다.

## 연합 서버별 기록

**연합 서버**는 어느 한 방향이라도 마지막 결과가 실패·거부인 피어를 먼저 보여 준다. 문제 그룹에서는 문제를 최근에 기록한 피어부터, 나머지는 활동을 최근에 기록한 피어부터 표시한다. 서버 주소 앞부분으로 검색하고, 상태 필터와 최근 활동순·주소순을 조합할 수 있다. 서버 한 줄을 펼치면 발신과 수신의 성공·일시 실패·거부 누계, 마지막 성공, HTTP 응답 코드와 발신 재시도 가능 시각을 볼 수 있다. 응답을 받지 못한 경우에는 HTTP 코드가 없다. 관측은 했지만 성공 기록이 없다면 **아직 없음**이다.

**전체 연합 트래픽 그래프**와 **이 서버의 트래픽 그래프 보기**에서는 현재 시간대를 포함한 최근 24개 시간대의 발신·수신 건수와 그중 실패·거부 건수를 본다. 과거 누계를 추정해 채우지 않고 이 기능을 적용한 뒤 기록한 관측만 최대 48시간 보관한다. 현재 시간대는 진행 중이고 빈 시간대는 기록이 없는 구간이다. 시간대는 관측이 PostgreSQL에 기록된 시각 기준이다. 그래프를 읽으려고 원격 서버에 요청하지 않는다.

- 발신과 수신은 별개다. 요약의 상태와 날짜는 각 방향에서 마지막으로 관측한 결과이며 서버 전체의 상태가 아니다. 수신 기록은 서명이 확인된 뒤에만 발신 서버에 귀속된다.
- 각 방향의 건수는 현재 보관 중인 기록의 누계이며 최근 7일로 잘라 합산한 값은 아니다. 마지막 관측이 7일을 지나면 해당 방향은 **관측 없음**으로 표시된다. 주소를 이미 알고 있어도 아직 어느 방향의 기록도 없을 수 있다. 관측 없음은 실패나 장애를 뜻하지 않는다.
- **발신 재시도 가능 시각**은 해당 주소에 적용 중인 발신 제한이 풀리는 가장 이른 시각이다. 그 시각에 실제 발송이 예약됐거나 성공한다는 뜻은 아니다. 수신은 이 제한을 따르지 않는다. 개별 발송의 재시도나 적체는 **작업 큐**에서 살핀다.
- 이 화면과 조회 API는 관리자 전용이며, 서버 주소·시각·건수·응답 분류만 표시한다. 개별 계정, 수신함 주소, 본문, 원격 오류 메시지는 표시하지 않는다.

## 운영을 종료한 서버 정리

1. **작업 모니터링 → 연합 서버**에서 서버를 펼쳐 **이 서버 관리**를 누르거나 주소를 직접 입력한다. `example.org`처럼 프로토콜과 경로는 빼고, 기본 포트가 아니면 포트까지 쓴다. 하위 도메인과 다른 포트는 별개다. 조회만으로 상대 서버에 연결하지 않는다.
2. **통신 중단**은 새 연합 발신·수신과 원격 조회를 차단한다. 보관한 글과 계정은 지우지 않는다. 통신 중단 전에 이미 보낸 요청을 회수하지는 못한다. 단순한 장애라면 데이터를 지울 필요가 없다.
3. 운영 종료를 확인했고 보관한 자료도 지워야 한다면 **삭제 전 최신 건수 조회**를 누른다. 원격 계정·글·미디어 캐시·팔로우 관계·대기 중인 발송을 확인하고 표시된 주소를 다시 입력한 뒤 **데이터 영구 삭제**를 누른다. 건수가 달라지면 다시 확인해야 한다. 삭제는 되돌릴 수 없다.
4. 정리 후에도 통신 중단은 유지된다. 같은 주소에서 다시 연합하려면 운영 주체를 확인하고 중단한 서버 목록에서 **통신 중단 해제**를 누른다. 기존의 도메인 차단과 발신 정지는 그대로 적용된다. 삭제한 글이나 팔로우가 복원되지는 않는다.

지운 글을 가리키던 로컬 답글과 인용글의 본문, 다른 서버의 글은 남긴다. 다른 서버가 함께 쓰는 사본은 삭제하지 않는다. 객체 저장소의 바이트는 워커가 정리한다. 이전 버전의 캐시 중 원본 주소가 바뀌어 어느 서버의 사본인지 확인할 수 없는 항목은 일반 캐시 만료 절차를 따른다.

## Misskey 화면과 비교

| 참조 화면 | NyatiLake에서 같은 질문을 확인하는 곳 |
|---|---|
| [Misskey 작업 큐](https://github.com/misskey-dev/misskey/blob/develop/packages/frontend/src/pages/admin/job-queue.vue)와 [개요](https://github.com/misskey-dev/misskey/blob/develop/packages/frontend/src/pages/admin/overview.queue.vue)는 Active·Delayed·Waiting을 따로 표시한다. 작업 큐는 완료·실패 지표 그래프, 개요는 `queueStats` 스트림의 이력과 갱신을 그린다. | **작업 큐**는 PostgreSQL 작업, JetStream 토큰, 워커의 pull 요청을 구분한다. 관리자 페이지를 열기 전부터 기록한 표본을 시각과 함께 보여 주며, 취소와 최종 실패를 나눈다. 큐 비우기나 일괄 재시도 대신 개별 발송의 안전한 재예약만 제공한다. |
| [Misskey 연합 목록](https://github.com/misskey-dev/misskey/blob/develop/packages/frontend/src/pages/admin/federation.vue)은 호스트 검색·상태·정렬을 제공하며, [인스턴스 상세](https://github.com/misskey-dev/misskey/blob/develop/packages/frontend/src/pages/instance-info.vue)는 호스트별 시간·일 단위 차트와 요청 시각을 보여 준다. | **연합 서버**는 주소를 안다는 사실과 실제 송수신 관측을 구분한다. 운영 이슈를 확인하도록 최근 문제와 최근 활동을 먼저 표시하고, 단일 피어와 전체의 발신·수신 관측을 따로 그린다. 수신 결과를 상대 서버의 가동 상태나 수신 대기열로 해석하지 않는다. |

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
| `remote cache commit failed` | 원격 캐시 객체를 저장한 뒤 DB에 캐시 항목을 확정하지 못했다. 현재 요청은 503이며 원격에서 받은 바이트를 그대로 보내지 않는다. PostgreSQL 상태를 확인한다. |

[연합 워커](../src/server/federation/delivery/mod.rs) · [실시간·정리 워커](../src/server/events.rs) · [원격 첨부](../src/server/federation/attachments.rs)

## 연합 발송과 수신

- 발송은 HTTP 2xx를 성공으로, 408·429·5xx와 전송 오류를 일시 실패로 분류한다. 그 외 HTTP 응답은 최종 실패로 확정한다. 일시 실패한 작업은 2초에서 최대 2,048초까지 지수 간격으로 다시 시도한다. 일시 실패 응답의 `Retry-After`가 더 길면 최대 한 시간까지 기다린다. **첫 실행을 포함한 16번째 실패**에서 종료한다. 실행에 들어갔지만 워커가 죽거나 DB 결과 기록이 실패하면 임대로 복구하며, 그 경우 시도 카운트가 16을 넘을 수 있다. 현재 수신 자격을 잃으면 발송을 취소한다. 종료된 선행 작업은 같은 발신자와 수신함 조합의 후속 작업을 풀어 준다. [발송 결과](../src/server/federation/delivery/mod.rs) · [수신 자격](../src/server/federation/delivery/permit/mod.rs)
- 같은 목적지에서 일시 실패가 이어지면 개별 작업과 별도로 해당 서버로 보내는 작업을 잠시 늦춘다. 이 제한은 2초부터 시작해 작은 무작위 지연을 더하며, `Retry-After`를 반영해 최대 한 시간까지 늘어날 수 있다. 성공 또는 최종 거부 응답을 받으면 제한을 해제한다. 로컬 서명·정책 오류와 취소는 원격 서버의 실패로 집계하지 않는다.
- 대기 건수와 최고령이 여러 표본 연속으로 증가하면 워커와 PostgreSQL·NATS 연결을 먼저 확인한다. `federation.retrying`과 HTTP 상태 집계가 늘면 원격 응답이나 연결 문제를 확인한다. 성공·최종 실패 기록은 7일간 보관한다. [조회 SQL](../scripts/monitor/queues.sql)
- 관리자가 **재시도**하면 같은 발송 행을 다시 예약한다. 활동 ID·수신함·누적 시도 횟수는 유지한다. API가 성공해도 원격 서버가 받았다는 뜻은 아니다. 워커가 실행 시점의 수신 권한을 다시 검사하고 HTTP 결과를 기록한다. 활성 임대, 권한 상실로 취소된 발송, 이미 성공한 발송은 다시 넣지 않는다. 최종 실패 뒤 같은 발신자·수신함에 후속 발송이 생겼으면 오래된 활동을 뒤늦게 보내지 않는다. 상태가 바뀌어 요청이 거절되면 새로 조회한다. NATS 토큰 삭제나 DB 직접 수정은 필요 없다. [재시도 경계](../src/server/events/monitoring/retry.rs)
- 연합 수신 중 서명 확인이나 참고 객체에 필요한 원격 문서는 요청 안에서 가져온다. `FEDERATION_INBOX_CONCURRENCY`의 기본값은 웹 프로세스당 16건이다. 서명 확인 뒤에는 같은 발신 서버의 동시 처리량을 전체의 1/4로 제한한다(내림, 최소 1건). 일시적 조회·처리 실패나 동시 요청 한도 초과는 503, 처리 시간 초과는 408, 검증 등 그 외 처리 실패는 400으로 응답한다. 503·408 뒤 실제 재전송 횟수와 주기는 보낸 서버에 달려 있다. 수신 실패 자체를 로컬 큐에서 다시 실행하는 절차는 없다. 서명이 확인되기 전에 거절된 요청은 서버별 기록에 나오지 않으므로 프록시 등의 상태 코드 집계를 함께 확인한다. [수신 처리](../src/server/federation/inbox.rs) · [원격 문서 조회](../src/server/federation/fetch.rs)
- `FEDERATION_DELIVERY_CONCURRENCY`는 워커당 기본 4건이다. `NYATILAKE_JOBS`(기본 64 MiB)와 `NYATILAKE_FEDERATION`(기본 8 MiB·20,000건)의 총량과 소비자의 `max_ack_pending`을 더 큰 양수로 설정할 수 있다. 파일 저장, WorkQueue, 가득 차면 새 작업 거절, 시간 만료 없음, 명시적 ACK 등 내구성 조건은 유지한다. [자원 예산](trial-instance.md#자원-예산)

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

브라우저 네트워크 탭에서 실패한 응답이 앱에서 왔는지 저장소에서 왔는지와 HTTP 상태를 확인한다. 원격 파일을 요청 중에 가져오는 작업은 발송 큐에 적재되지 않는다. 캐시 저장소 쓰기에 실패하면 현재 요청은 503이며 원격 원본으로 우회하지 않는다. 운영 기록에는 경로 유형, 상태, 발생 시각만 남기고 비공개 첨부 주소·인증 정보·요청 본문은 공유하지 않는다.

[미디어 전달 방식](trial-instance.md#미디어-전달-방식)부터 확인한다. S3 직접 제공을 진단할 때는 합성 표본의 객체 URL을 쿠키나 자격 증명 없이 열어 기본 URL·객체 키·저장소나 CDN의 익명 GET 설정을 확인한다. 아래는 **현재 빌드**의 진단 기준이다. 앱 주소에서 404를 받아도 저장소의 객체가 비공개라는 뜻은 아니다.

| 경로·조작 | 다시 시도하는 방법과 범위 |
|---|---|
| 원격 글 첨부 `/remote-media/…` | 연합 설정과 원본 도메인 정책을 확인한다. 재사용할 사본이 없으면 요청 중에 원격 바이트를 검증하고 저장한다. 다운로드도 같은 사본을 쓴다. [수신 첨부](../src/server/federation/attachments.rs) |
| 원격 프로필 사진·배너 `/profile-media/…`와 원격 이모지 `/remote-…-icons/…` | 연합 설정, 원격 문서의 이미지·이모지 선언을 확인한다. 일반 경로는 유효한 사본이 없으면 필요에 따라 원격에서 다시 받는다. 멘션·계정 추천의 `/profile-media/{account}/avatar/cached`는 사본이 없거나 재검사 시점이 지나면 원격에 요청하지 않는다. [프로필](../src/server/federation/actor.rs) · [이모지](../src/server/emojis.rs) |
| 원격 서버 아이콘 `/site-icons/…` | 워커는 홈페이지의 아이콘을 우선하며 매니페스트도 확인한다. 기동 시와 약 1분마다 최근 7일 내 연합에 성공한 서버 중 아이콘 예산의 절반(내림, 최소 1곳·최대 32곳)을 골라 사본이 없거나 만료가 가까우면 갱신을 예약한다. 갱신 기준은 만료 이틀 전과 유효 기간의 절반 중 더 짧은 쪽이다. 화면을 열어도 외부에 요청하지 않는다. 사본을 읽을 수 없으면 대체 아이콘을, 이름이 없으면 호스트 이름을 쓴다. [사이트 정보 워커](../src/server/federation/site_profile.rs) |
| 로컬 첨부 업로드·`/media/…` 읽기 | 업로드마다 이미지를 검증하고 저장을 한 번 실행하며, 저장에 60초 제한이 있다. 실패가 반복되면 S3 연결·권한·용량을 확인한 다음 다시 올린다. 실패한 DB 예약은 즉시 정리 대상으로 넘기거나 24시간 후 미게시 첨부 정리에서 회수한다. 404라면 원본과 미리보기 각각의 메타데이터와 S3 객체를 확인한다. [로컬 첨부](../src/server/media.rs) |
| 미게시·삭제 첨부 정리 | 정리 작업은 매 실행 뒤 5초 대기한다. 내구성 있는 `media.delete` 작업은 삭제 성공 뒤 ACK하며, 삭제 오류나 ACK 유실이면 JetStream이 미확인 작업을 다시 전달한다. 자동 종료 횟수 제한은 없다. 반복 실패 시 S3를 먼저 복구하고 `effects.awaiting_ack`와 최고령이 줄어드는지 확인한다. [첨부 정리](../src/server/media.rs) · [작업 소비자](../src/server/events.rs) |
| 이관 파일·기존 연합 링크 | 이관 파일은 원본과 대상 파일을 확인한 뒤 복원 CLI를 다시 실행할 수 있다. `/ap/media/`는 `/media/`와 같은 파일을 제공한다. [기존 주소 검사와 복원](cutover-media.md#기존-주소-유지) |

검증한 원격 사본과 직접 제공용 레거시 이모지 파생본은 `remote-cache/`에 둔다. 유효 기간은 저장 시점부터 `REMOTE_CACHE_DAYS`(기본 7일)다. 앱 프록시와 S3 직접 제공 모두 조회로 연장하지 않는다. 워커가 저장한 사이트 아이콘(`public/site-icons/`, 기본 64개·2 MiB)과 나머지 사본(기본 16,384개·512 MiB)의 한도는 별개다. 뷰어와 별도 미리보기는 파일 두 개로 세되 함께 교체·회수한다. 한 쌍만으로 예산을 넘으면 S3에 쓰기 전에 413으로 거절한다.

예산을 낮추면 해당 종류의 다음 저장 때 만료된 항목부터, 그다음 저장 시각이 오래된 순서로 회수한다. 회수한 파일은 한 시간 유예 후 최대 100개씩 삭제한다. 대기 중인 파일과 아직 게시하지 않은 파일 때문에 버킷의 실제 사용량은 아래 집계보다 클 수 있다. URL 자체에 만료 기한이 생기는 것은 아니다. 로컬 글의 `attachments/`와 로컬 이모지 원본의 `emojis/`는 이 캐시 정리 대상이 아니다. [보존 기간의 근거](decisions/20261113-02-remote-retention.md)

```sql
SELECT site_icon, objects, bytes AS indexed_bytes FROM remote_cache_usage;
SELECT count(*) AS pending_deletes FROM emoji_object_cleanup WHERE storage_key LIKE 'remote-cache/%';
```
