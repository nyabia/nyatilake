# ActivityStreams 확장은 무시하되 해석 경계는 지킨다

상태는 `implemented`다.

## 결정과 이유

[Activity Streams 2.0 §5](https://www.w3.org/TR/activitystreams-core/#extensibility)는 소비자가 모르는 확장만을 이유로 처리를 중단하거나 오류를 내지 말라고 규정한다. 처리할 수 있는 `Person`이나 `Note`에 추가된 독립 확장 용어는 계정 조회나 글 수신을 막지 않는다. 모르는 활동을 지원하는 활동으로 해석하거나, 알 수 없는 값으로 필수 필드를 대신 채우지는 않는다.

- **일반 규칙:** 제품별·용어별 허용 목록 없이 독립 확장을 무시한다. 읽지 않는 일반 속성은 동작에 반영하지 않는다. 인라인 `@context`에서도 고정 프로파일의 의미와 독립적인 정의는 해석에 쓰지 않고 통과시킨다. 독립된 HTTP(S) 확장 IRI, 같은 인라인 객체에서 선언한 확장 접두사 참조, 이 두 형태를 가리키는 단순 `@id` 정의, 알려진 확장 어휘와 이름공간만 공유하는 신규 용어를 모두 허용한다. 확장 이름을 제품별 목록에 추가할 필요는 없다.
- **보호는 알려진 확장 어휘의 이름공간이 아니라 의미에 건다.** 알려진 용어의 보호는 고정 어휘가 지정한 정확한 의미 IRI에 적용한다. 컴팩트 문자열과 객체 정의의 `@id`는 고정된 접두사로 해석하여 비교하고, 그 IRI들의 의미를 바꾸는 정의를 거부한다. 알려진 확장 어휘와 이름공간을 공유한다는 사실만으로 별개인 개별 IRI를 거부하지 않는다. ActivityStreams와 보안 이름공간, 고정 예약 키는 전체로 보호한다.
- **허용하는 인라인 정의 형식:** `@id` 문자열에 선택으로 `@type`(`"@id"` 또는 `"@json"`)과 `@container`(`"@list"` 또는 `"@set"`)를 둔다. 예를 들어 Mastodon의 `focalPoint`는 목록이고, 일부 서버의 채팅 확장은 JSON 리터럴이다. 독립 확장의 `@json`은 값의 형식 선언일 뿐이다. 그 값을 ActivityPub 객체로 해석하거나 프로필의 단순 속성으로 승격하지 않는다. 이 밖의 키가 있는 정의는 거부한다.
- 소비하는 필드·별칭의 재정의, 다른 이름을 코어·보안 필드나 JSON-LD 키워드에 연결하는 별칭, 알려진 용어의 의미를 바꾸는 접두사 재정의는 계속 거부한다. 의미 변경 여부를 알 수 없는 원격 context, `@import`, 범위별 context, `@base`·`@vocab` 변경, context 초기화, `@graph`와 중복 JSON 키도 거부한다. 기존 고정 context는 네트워크 조회 없이 처리한다. 서명·canonical ID·소유권·공개 범위 검사를 적용한다. `@context` 배열에 별도 항목 수 상한을 두지 않고 문서 전체의 바이트·깊이·노드 한도로 검증한다. 이미 파싱한 값을 검증할 때도 `@context`의 내부 노드를 집계한다. [JSON-LD context 규칙](https://www.w3.org/TR/json-ld11/#the-context)
- [연합과 표현 원칙](../../CORE_PRINCIPLES.md#연합과-표현)에 따라 확장 값과 선언은 해당 객체의 `raw_json`에 보존한다. 코어가 해석하지 않은 값을 권한 판정, 외부 조회 또는 원격 원본의 재전송에 사용하지 않는다. 진단이 필요하면 실패 단계와 사유 분류를 기록하되 확장마다 경고를 남기거나 원문·서명 헤더를 로그에 넣지 않는다.

## 근거와 검증 기준

**과거 기록(수정 전과 최초 완화 시점).** 공개 Sharkey actor와 같은 서버의 공개 글 샘플은 ActivityPub GET에 HTTP 200을 반환했고 canonical ID도 맞았다. 수정 전에는 두 응답 모두 Rust 파서에서 `unsupported or redefined context term`으로 거부됐다. 인라인 정의 중 미등록 11개만 뺀 대조군은 둘 다 통과했고, `actor` 재정의를 추가한 대조군은 거부됐다. 최초 완화 시점의 합성 `Person`·공개 `Note`와 허용 목록 밖의 독립 확장 정의는 원본 값 그대로 읽히고, 핵심 용어의 재정의·별칭·접두사 재바인딩은 거부되는 것을 회귀 검사로 확인했다. 수정한 파서에서 위 Sharkey 응답 두 건을 다시 읽었다. 루프백 피어와 폐기용 PostgreSQL 18에서 WebFinger 핸들 조회, 팔로우 관계가 있는 피어의 서명된 `Announce` 수신, 캐시에 없던 원문의 홈 피드 표시를 확인했다. 당시 개정판에 대한 기록이며, 이번 개정의 결과로 주장하지 않는다.

**현재 재현(이번 개정 전, 확인됨).** Mastodon 5.0.0-nightly.2026-11-24의 공개 actor `https://mastodon.social/actor`는 수정 전 파서에서 거부됐다. 문서의 인라인 `@context`에서 `featuredTags: {"@id": "toot:featuredTags", "@type": "@id"}`와 `featuredCollections: {"@id": "https://w3id.org/fep/7aa9#featuredCollections", "@type": "@id"}` 정의를 함께 빼면 통과하므로, 두 정의를 제외한 문서 자체는 문제가 없다. 둘 다 알려진 확장 어휘와 이름공간만 공유하는 신규 용어(toot 이름공간, 등록 용어 `canFeature`가 속한 FEP-7aa9 이름공간)이며, 이번 개정 전에는 이름공간 단위로 보호해 거부됐다. Lake가 보낸 `Announce` `https://lake.naru.cafe/notes/atyz6jbrd7/activity`(자신의 outbox가 알린 `@context` 사용)와 canonical 원문 `https://mastodon.social/ap/users/117211217565455108/statuses/117674344761663430`은 수정 전 파서도 통과했다.

**수정 후(확인됨).** Rust 단독 파서 검사 13건이 통과했다. 실제 공개 문서로 Mastodon의 공개 actor `https://mastodon.social/actor`, canonical GeekNews 글, Lake의 actor와 Lake의 `Announce`(outbox가 알린 `@context` 사용)가 거부 없이 읽혔다. stable 서버 빌드를 격리 루프백 피어·폐기용 PostgreSQL 18·임시 NATS/S3와 함께 돌렸다. 실제 서명 `Announce`를 `/ap/inbox`로 HTTP 202로 접수했다. 원문 해석 과정에서 루프백 작성자의 actor GET이 공개 Mastodon의 actor `@context`(아바타의 `focalPoint` 컨테이너 선언과 고정 어휘에 없는 신규 `toot` 용어 포함)를 실었고, 캐시에 없던 원문과 그 작성자를 한 번씩 조회했으며, 로그인한 홈 피드에는 리노트만 독립 항목으로 나타났다.

**한계.** 재현은 격리 루프백 피어와 공개 문서 파싱까지이며 제품 간 양방향 흐름을 확인하지 않았다. GeekNews의 서명된 actor 응답과 운영 River의 실제 배달·처리 상태는 미관측이다. 운영 배포와 과거 글의 소급 수집은 검증 대상이 아니다.

## 검토한 대안

관측한 용어만 허용 목록에 추가하면 이번 문서는 읽히지만 다음 독립 확장에서 다시 막힌다. 이번 actor가 바로 야간 빌드에 새로 등장한 toot 용어와 FEP-7aa9 용어 때문에 막힌 사례다. 알려진 확장 어휘의 이름공간 전체를 보호해도 같은 실패가 반복된다. 반대로 `@context`를 통째로 무시하면 송신자가 선언한 주체·대상·공개 범위를 다른 뜻으로 읽을 수 있다. 전체 JSON-LD 처리나 임의 원격 context 조회는 도입하지 않는다.

[기존 연합 입력 결정](20261113-compacted.md#20261113-c03) · [리노트 원문 조회](20261121-public-note-context.md) · [JSON 파서](../../src/server/federation/context.rs) · [확장 정의 검사](../../src/server/federation/context/extensions.rs)
