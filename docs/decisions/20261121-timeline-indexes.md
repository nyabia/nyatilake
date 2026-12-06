# 후보 분포에 따른 홈·로컬 타임라인 조회

- 상태: `implemented`

## 결정과 이유

홈은 동일한 PostgreSQL 스냅숏에서 현재 커서 근처를 먼저 읽는다. 여기에 화면을 채울 글이 부족하면, 자기 글·팔로우한 작성자·지정 수신 글의 인덱스에서 나머지를 찾는다. 두 구간에 같은 권한·차단·뮤트·답글 판정을 적용하고, 순서를 합친 뒤 한 번만 카드 데이터를 구성한다. 홈 후보가 밀집한 계정과 드문 계정은 서로 다른 조회 비용을 보인다. 단일 조회 방식은 어느 한쪽에서 누적된 글 수나 작성자 수에 비례하는 비용을 냈다. [측정과 방법](../timeline-workload.md) · [홈 구현](../../src/server/feeds/home.rs)

과거 후보도 먼저 ID만 모아 한 번에 권한을 검사한다. 숨겨진 글이 이어지면 현재 정책을 적용한 작성자별 최신 글로 순위를 정한다. 남은 자리가 K개면 최신 글 순위가 K위 밖인 작성자의 글은 최종 K개에 들어갈 수 없어, 상위 K명과 직접 지정된 수신 글만 합쳐도 페이지가 정확하다. 이 마지막 조회에 진입할 때 해당 읽기 트랜잭션의 남은 구간에서 PostgreSQL JIT를 끈다.

로컬 타임라인은 살아 있는 로컬 공개 글의 ID를 PostgreSQL 부분 인덱스에 유지한다. 계정 origin과 글의 로컬 여부는 복합 외래키로 묶는다. 이관과 새 글 쓰기가 같은 인덱스를 채우며 글 삭제·공개 범위 변경은 같은 트랜잭션에 반영된다. 읽을 때 조회자의 현재 권한을 적용한다. [DB 이관](../../migrations/2026-11-21-000030_local_timeline/up.sql)

## 검토한 대안

Misskey는 홈·로컬 등 용도별로 최근 ID를 Redis 목록에 쌓고 크기를 제한한다. Mastodon은 활성 계정의 홈을 Redis 정렬 집합으로 유지하고 오래된 항목을 잘라낸다. 이 방식도 차단·팔로우 변경, 늦게 들어온 글과 캐시 범위 밖 페이지를 처리할 원본 조회가 필요하다. 사용자별 쓰기 팬아웃은 읽기 빈도와 비용이 이를 정당화할 때 다시 판단한다. [Misskey 팬아웃 구현](https://github.com/misskey-dev/misskey/blob/develop/packages/backend/src/core/FanoutTimelineService.ts) · [Mastodon 피드 구현](https://github.com/mastodon/mastodon/blob/main/app/lib/feed_manager.rb) · [최근 캐시와 과거 계산](20261113-01-timeline-growth.md)

NATS는 변경 알림과 영속 작업을 전달한다. KV 값 하나에 사용자별 피드 전체를 넣으면 글 하나가 도착할 때마다 목록을 다시 쓰고 작성자·커서별 조회를 별도로 구현해야 한다. 현재는 정렬과 조회 권한이 함께 있는 DB에서 이 비용을 줄인다. [NATS의 역할](../architecture.md#nats의-역할과-한계) · [JetStream KV](https://docs.nats.io/learn/key-value/)
