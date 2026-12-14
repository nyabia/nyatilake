# 연합 지원 범위

여기는 수신 측면의 현재 지원 목록이다. 합성·실 피어 검증 결과는 [제품별 실험](federation-testing.md)에 두고, 이 문서는 코드에서 확인되는 접수 경계만 다룬다. 미래 항목은 디자인 표시로 현재와 분리한다. 여기서 미지원은 처리 범위에 없다는 뜻이고, 제품 단위 제외는 명시적 제외 절에 따로 둔다.

## 현재 수신하는 활동

모든 수신은 [inbox.rs](../src/server/federation/inbox.rs)에서 먼저 media type·Host·요청 행의 digest를 확인하고, 이어서 actor 문서를 조회·검증해 얻은 키로 서명을 확인한 뒤, [receive.rs](../src/server/federation/receive.rs)의 `receive`가 활동 종류를 나눈다. 서명자 본인 활동만 받고(`actor`와 `id`의 출처를 함께 확인) 중복 receipt를 먼저 기록한다.

| 활동 | 접수 조건 | 소스 |
|---|---|---|
| Create | object가 JSON으로 내장된 `Note`·`Question`뿐. URI 문자열 참조만 오는 경우는 거부하고, `Article`·`Page`·`Event`·`Video`·`Audio` 같은 다른 object type은 글로 변환하지 않는다. 작성자는 서명 actor, 글 ID는 actor와 같은 출처. 활동과 object의 주소에서 공개·홈·팔로워·지정을 정한다. `name`과 `inReplyTo`가 있고 투표 작성자만 주소에 담긴 `Note` Create는 투표로 소비한다 | [receive.rs `create_note`](../src/server/federation/receive.rs) · [question.rs `receive_vote`](../src/server/federation/question.rs) |
| Update (actor) | object type이 `Person`·`Application`·`Service`이고 object ID가 서명 actor와 같을 때 프로필을 갱신한다. 남의 프로필 Update는 거부 | [receive.rs](../src/server/federation/receive.rs) |
| Update (Note·Question) | 서명한 작성자의 기존 객체만 수정한다. `updated`가 더 새로운 본문·CW만 수용하고 공개 범위와 수신자를 넓히지 않는다. `Question`의 표 집계·마감은 보기 구성과 단일·복수 선택 검사를 별도로 거친다. | [본문 수정](../src/server/federation/receive/edits.rs) · [투표 갱신](../src/server/federation/question.rs) |
| Announce | 활동과 원문이 각각 공개 또는 홈이어야 한다. 원문이 홈이면 리노트 역시 홈으로 저장한다. 삭제된 글이나 순수 리노트는 원문으로 받지 않는다. 아직 저장하지 않은 원문은 로컬에서 팔로우한 actor의 Announce에 한해 조회한다. | [receive.rs `announce`](../src/server/federation/receive.rs) |
| Delete | object가 서명자의 저장된 글(같은 출처, `federation_objects`의 소유 행)일 때만 삭제로 반영한다. actor 자신의 삭제는 처리하지 않는다. 처리한 삭제는 저장 기록에 `Tombstone`(`formerType: Note`)을 남긴다. ID를 참조한 Delete만 받고 단독 `Tombstone` 객체는 받지 않는다 | [receive.rs `delete_note`](../src/server/federation/receive.rs) |
| Follow | 로컬 계정에 대한 팔로우 요청. 잠긴 계정은 승인 전까지 대기 | [receive.rs `follow`](../src/server/federation/receive.rs) |
| QuoteRequest | 공개·홈 인용에 대한 FEP-044f 요청과 그에 대응하는 Accept·Reject를 처리한다. 요청자·원문 작성자·객체와 허가 증표의 관계를 확인한다. | [요청·응답](../src/server/federation/quote_handshake.rs) · [인용 검증](../src/server/federation/quotes.rs) |
| Accept / Reject | Follow에 대한 응답은 보낸 요청과 관계를 대조한다. 인용 요청에 대한 응답은 별도 인용 승인 처리로 분기한다. | [receive.rs](../src/server/federation/receive.rs) |
| Undo | 저장한 Announce(공유 삭제), Like·EmojiReact·EmojiReaction(반응 삭제), Follow(관계·대기 삭제)를 취소한다. 내장 object의 actor와 원래 행위자를 대조한다. Misskey의 계정 쌍형 Follow 취소는 서명자가 내장한 object에 그 형식이 명시된 경우에만 별도 해석한다. | [receive.rs `undo`](../src/server/federation/receive.rs) |
| Like · EmojiReact · EmojiReaction | 서명 actor가 열람할 수 있는 글의 반응을 받는다. 지정 공개 글과 순수 리노트는 대상에서 제외한다. `Like`는 내용이 없으면 기본 하트다. 커스텀 이모지는 `Emoji` 태그와 라벨이 맞아야 하고, 발행 권한이 actor와 같은 출처인 아이콘만 보관한다. | [reaction.rs `like` · `incoming_reaction`](../src/server/federation/receive/reaction.rs) |

참조 경로는 별도다. 답글의 부모나 Announce의 원문을 처음 받을 때 [reference.rs](../src/server/federation/reference.rs)에서 원래 주소를 조회한다. `Note`·`Question`이고 object ID가 조회 URL과 같으며 작성자 출처가 일치해야 한다. 답글 부모 조회는 `Public`이 `to`에 있는 글만, Announce 원문 조회는 `Public`이 `cc`에 있는 홈 글까지 받는다. 참조만으로 원글을 독립 타임라인 항목으로 올리지 않는다.

리노트·인용·리액션·고정 글로 가져온 글이 답글이고 바로 위 원문이 없으면 [연합 워커](../src/server/federation/parent_lookup.rs)가 부모 한 단계만 찾는다. 부모 글은 익명으로 조회한다. 로그인이나 서명이 있어야 읽을 수 있는 글은 가져오지 않는다. 기존에 누락된 관계 중에도 공유·반응·고정 기록이 남아 있는 일부를 이관 때 한 번 선별한다. 글을 열거나 새로고침해도 추가 조회가 시작되지는 않는다.

같은 부모 주소를 한 작업으로 합치고 서버 전체에서 작업 간격을 최소 5초로 제한한다. 일시적 실패 때만 처음 시도를 포함해 최대 세 번 시도한다. 작업은 한 시간 뒤 만료된다. 대기열이 가득 차거나 조회에 실패해도 이미 받은 답글은 남으며, 나중에 원문이 직접 도착하면 권한을 확인해 연결한다.

### 원격 글의 길이

| 무엇을 세는가 | 한도 |
|---|---:|
| 수신함의 HTTP 본문 전체(`Create`의 바깥 활동 포함), 또는 조회 응답 문서 하나 | 10 MiB |
| 한 참조 조회 흐름에서 받은 응답의 합계(작성자 등 포함) | 40 MiB |
| 원격 `Note`·`Question`의 HTML 본문을 변환하기 전 UTF-8 크기 | 256 KiB |
| 변환해 저장할 본문 또는 명시한 MFM 원문(인용 링크를 덧붙이는 경우 그 길이도 포함) | 유니코드 문자 65,536개 |

새 글이 이 한도를 넘으면 일부만 저장하지 않는다. 수신함에 직접 온 글은 거부하고, 조회한 원문은 가져오지 않는다. 답글 부모처럼 없어도 처리할 수 있는 참조라면 이미 받은 글은 남는다. 저장한 글의 본문 수정에도 같은 본문 한도를 적용한다. 로컬 작성 한도인 5,000자, 내용 경고·프로필 및 첨부 파일 한도는 그대로다. `Article` 객체를 새로 지원하는 것은 아니다.

문서 크기는 [기존 호환 기준](decisions/20261125-activitystreams-extensions.md#activitypub-문서-크기)을 유지한다. 확장 속성 수나 JSON 노드 수로 따로 거부하지 않으며, JSON 파서의 재귀 제한은 유지한다.

아래 세 번째 예시는 문장만 세면 3만 자가 안 되지만 HTML을 일반 텍스트로 바꿀 때 링크 각주가 붙어 32,768자를 넘는다. 원격 본문은 각주를 포함해 65,536자까지 받아 이런 글을 보존하고, 피드와 검색이 읽을 본문은 UTF-8 기준 최대 256 KiB로 제한한다. HTML 표시나 MFM 해석이 자체 복잡도 한도를 넘으면 보관한 일반 텍스트나 원문을 보여 준다.

합성 공개 `Note`를 압축 없이 UTF-8 JSON으로 비교했다. 깊이는 루트를 0으로 세고, 노드 수는 키를 제외한 JSON 값의 수다. `source`는 마크다운 원문 문자열, 태그·첨부는 각각 JSON 배열의 바이트 수이며 첨부 파일 자체는 문서에 들어가지 않는다.

| 합성 글 | 본문 글자¹ | HTML 바이트 | `source` 바이트 | 태그 / 첨부 바이트 | 원문 GET / inbox `Create` 바이트 | GET / `Create` 노드·깊이 |
|---|---:|---:|---:|---:|---:|---|
| 한글 문단 | 8,120 | 20,000 | 19,798 | 2 / 2 | 40,176 / 40,400 | 13·2 / 20·3 |
| 링크·서식과 첨부 설명이 있는 글 | 23,142 | 129,276 | 69,424 | 1,973 / 1,793 | 203,444 / 203,668 | 141·3 / 148·4 |
| 문단과 링크를 더 늘린 글 | 29,435 | 164,865 | 88,738 | 1,973 / 1,793 | 258,533 / 258,757 | 141·3 / 148·4 |

¹ 마크업·문단 구분·링크 각주를 더하기 전 문장 기준. 예전 기준에서 첫 글은 5,000자, 둘째는 HTML 100,000바이트, 셋째는 문서 200 KiB에 각각 먼저 걸린다. 세 글 모두 당시 깊이 32·노드 10,000개에 못 미친다. 셋째와 같은 크기의 원문 두 개와 첫째 크기의 원문 하나를 같은 흐름에서 조회하면 작성자 응답을 빼고도 557,242바이트로, 예전 참조 합산 한도 512 KiB를 넘는다.

발신 [리액션](../src/server/federation/outgoing/reactions.rs)은 공개·홈·팔로워 한정 글에서 원격 원저자와 반응한 사람의 원격 팔로워에게 개별 inbox로 보낸다. 팔로워 한정 글도 원문 본문이나 첨부 대신 원문 주소와 리액션을 전달하며, 수신자의 원문 열람 권한은 바뀌지 않는다. 지정 공개 글에는 리액션을 보내지 않는다. `record_reaction_attempt`가 발송 시도한 inbox를 기록한다. 이후 팔로우 관계가 바뀌더라도 `Undo`는 새 팔로워에게 보내지 않는다.

### 내가 누른 반응과 수정이 상대에게 보이는가?

리액션은 `Like`에 이모지를 담아 보낸다. [Mastodon](https://docs.joinmastodon.org/spec/activitypub/#supported-activities-for-statuses)은 이를 즐겨찾기로 처리하고, [Misskey](https://misskey-hub.net/en/docs/for-users/features/reaction/#reaction-acceptance)도 글의 허용 정책에 따라 하트로 표시할 수 있다. 본문·내용 경고 수정은 같은 글 주소의 `Update`다. Mastodon은 `updated`가 있는 본문 수정을 지원하지만, [Misskey 2026.11.1의 수신 처리](https://github.com/misskey-dev/misskey/blob/2026.11.1/packages/backend/src/core/activitypub/ApInboxService.ts#L784-L806)는 일반 `Note` 수정을 적용하지 않는다.

상대가 원래 이모지를 표시할지는 전송 전에 확정할 수 없다. [NodeInfo 2.1](https://github.com/jhass/nodeinfo/blob/main/schemas/2.1/schema.json)에는 글별 리액션 허용 정책 필드가 없다. 선택기는 서버 이름만으로 이모지를 비활성화하지 않는다.

내 서버의 저장 성공, 상대 수신함의 HTTP 응답, 상대가 실제 읽는 화면은 서로 다른 결과다. 운영자는 발송을 시도한 수신함과 오류까지 확인할 수 있지만 2xx나 제품명만으로 특정 사용자의 화면에 이모지·새 문장이 반영됐다고 단정할 수 없다. [공유 수신함에서의 분배](https://www.w3.org/TR/activitypub/#shared-inbox-delivery)도 상대 서버의 몫이다.

actor 조회([actor.rs `verify_person`](../src/server/federation/actor.rs))는 `Person`·`Service`·`Application`·`Group`·`Organization`을 같은 일반 계정으로 보관한다. `Group`·`Organization`에 포럼·중재 같은 별도 제품 의미를 붙이지는 않는다.

[원격 첨부](../src/server/federation/attachments.rs)는 글 수신 시점이 아니라 파일을 요청할 때 필요한 사본을 가져와 검증한다. 독자에게 원격 원본 주소를 노출하지 않는다. [글 발송](../src/server/federation/delivery/mod.rs) 시 배달 대상은 확인하지만 첨부 링크를 수신자별로 바꾸지 않는다. [미디어 조회 원칙](../CORE_PRINCIPLES.md#미디어-조회) · [경로별 응답](api.md)

- Misskey의 `_misskey_followedMessage`는 프로필에서 읽을 수 있는 공개 문자열이다. NyatiLake는 팔로우가 성립하면 로컬 팔로워에게 그 문구를 알린다. [Misskey 팔로우 안내](https://misskey-hub.net/en/docs/for-users/features/follow/) · [Person 속성](../src/server/federation/properties.rs)
- 프로필의 `attachment`에서 `schema:PropertyValue` 이름과 값을 읽는다. 로컬 추가 정보는 순서를 지켜 발행하고, 외부의 검증 배지를 복사하지 않는다. `featured`와 그 컬렉션의 `Add`·`Remove`는 고정글에만 사용한다. 고정 태그나 임의의 컬렉션 변경은 지원하지 않는다. [Mastodon의 ActivityPub 확장](https://docs.joinmastodon.org/spec/activitypub/) · [고정글 수신·발행](../src/server/federation/featured.rs)
- 글 첨부의 `blurhash`는 ActivityPub 필수 필드가 아니라 [Mastodon의 확장](https://docs.joinmastodon.org/spec/activitypub/#blurhash)(`http://joinmastodon.org/ns#blurhash`)이다. 해시는 흐린 색 미리보기에만 쓴다. 해시 유무가 민감 표시나 열람 권한을 바꾸지 않으며, 누락되거나 잘못된 값 때문에 원본을 미리 가져오지 않는다.
- 동영상만 있는 Misskey 글의 `video/x-m4v` 첨부는 MP4로 취급한다. 사진이나 실행 파일을 확장자만 보고 동영상으로 제공하지 않는다. 파일의 컨테이너와 HTTP 형식이 맞아야 프록시가 `video/mp4`로 응답한다.

인용은 `quote`·`quoteUri`·`quoteUrl`·`_misskey_quote` 또는 인용 관계를 명시한 Link 태그의 `rel` 문자열·배열에서만 찾는다. 일반 본문 링크는 카드로 바꾸지 않는다. 원문에 `canQuote`가 없으면 인용 가능으로 본다. 정책이 있으면 자동 승인 대상이거나 원저자 서버가 발급한 해당 인용의 `QuoteAuthorization`을 검증해야 카드로 연결한다. URL만으로 승인을 대신할 수 없다. 원문 열람 조건은 별도로 적용한다. 홈은 ActivityPub에서 `Public`을 `cc`에 넣으며 인용할 수 있지만 공개 피드의 독립 항목으로 승격하지 않는다. [인용 검증](../src/server/federation/quotes.rs)

발신은 Misskey 구형 인용 표기와 FEP-044f 인용·승인을 함께 다룬다. 인용 허용을 바꾼 뒤 새 요청을 처리할 때 현재 정책을 확인하며, 이미 외부에 전달된 사본의 철회나 상대 화면 반영은 보장하지 않는다. 이관·기존 글의 과거 인용 거부 의사를 추측해 소급 적용하지 않는다. 작성자는 자신의 공개·홈 글을 수정해 허용할 수 있다.

조회 시점에 삭제된 증표는 인정하지 않으며 서명된 Note Update에서는 증표를 다시 검증한다. 이 서버가 요청한 인용에 원저자가 서명한 Reject 또는 승인 증표의 Delete가 도착하면 인용 관계를 제거하고 기존 수신자 중 여전히 적격한 대상에게 이 서버 작성자의 Update를 보낸다. 상대의 Delete나 서명을 그대로 전달하지 않는다. 일반적인 수동 승인 UI는 없으며, 요청하지 않은 제3자 증표의 단독 Delete는 추적하지 않는다. 이미 저장한 카드 전체의 일괄 철회·주기적 재검증이나 기존 링크 전용 글의 일괄 변환은 지원하지 않는다. 화면에 표시하는 원격 배달 글에 작성자에게 묶인 명시적 인용 정보와 적격한 캐시 원문이 있으면 일부 카드를 조회 중 복구한다. 출처나 허가가 불확실하면 링크로 남으며, 이때 DB를 쓰거나 원격 조회·새 피드 항목·알림을 만들지 않는다.

### 인용 원문 다시 확인

연합이 켜진 서버에서 **인용한 글**의 ActivityPub `id`를 지정한다. 원문 주소나 NyatiLake 내부의 글 주소가 아니다.

```sh
nyatilake repair-quote https://social.example/notes/abc123
```

이미 배달된 공개·홈 글의 서명된 정보에서 명시적 인용 대상만 찾는다. 원문이 없을 때만 일반 수신과 같은 절차로 원문과 작성자를 확인한다. 공개·홈 원문이고 별도 승인 증표 없이 인용이 허용될 때만 참조용 사본을 보관한다. 원문을 새로 배달하거나 알림을 보내지 않는다. 성공하면 글을 다시 연다. 이미 원문이 있으면 원격 조회를 반복하지 않는다.

## 모르는 것과 응답 코드

- 모르는 확장 속성은 내용이 아니라 데이터로 남는다. 고정 프로파일은 원격 `@context`를 가져오지 않고 해석하고, 정의되지 않은 일반 필드는 무시한다. 의미를 재정의하는 용어와 미등록 컨텍스트만 거부한다. [context/extensions.rs](../src/server/federation/context/extensions.rs) · [확장 처리 결정](decisions/20261125-activitystreams-extensions.md)
- LitePub은 문서 `id`와 같은 HTTPS 출처의 `/schemas/litepub-0.1.jsonld`를 최상위에 선언한 경우만 지원한다. 이때 언어 미지정(`@language: "und"`)을 허용한다. 내용 경고가 빈 문자열이고 `sensitive`가 참이 아니면 인용 카드에 원문을 표시한다.
- 원격 조회의 서명자를 처음 보는 피어는 `/ap/instance`에서 공개 키와 같은 출처의 빈 `outbox`를 확인할 수 있다. 등록된 객체형 용어는 `@id`의 고정 접두사 표기와 같은 전체 IRI 표기를 구별하지 않지만, `@type` 등 다른 속성은 일치해야 한다. `movedToUri`는 등록된 `as:movedTo` 표기만 받아들인다. 이 표기를 읽는 것과 `Move` 활동을 지원하는 것은 별개다.
- 프로파일에 없는 활동 type과 object type은 지원 목록에 없는 것으로 처리한다. 제3자 어휘 전체를 열거하지는 않는다. 예: `Move`, `Flag`를 비롯한 나머지는 `unsupported activity`로 거부한다. [receive.rs](../src/server/federation/receive.rs)
- HTTP 응답은 코드에 있는 그대로다. 처리·검증 실패(크기 초과, media type, Host, 서명, 컨텍스트, 소유권, 미지원 종류)는 400, 일시 장애는 503, 25초 초과에는 408, 연합 비활성 시 수신함은 404, 접수 성공은 202다. 202는 핸들러가 요청을 받아들여 처리했음을 뜻하고, 중복·무효 작업은 저장 변경 없이도 202다. 상대 화면 반영은 따로 관찰한다. [inbox.rs](../src/server/federation/inbox.rs)
- 수정한 글은 원래 객체 URI에서 갱신된 `Note` 또는 `Question`으로 읽는다. 삭제한 공개 객체를 조회하면 원래 ID의 `410 Tombstone`만 반환하며 새 글 주소는 넣지 않는다. 다시 쓴 글로 가는 `307`은 HTML 조회에만 적용하고 이전 글·새 글의 공개 범위와 현재 요청자의 열람 권한을 검사한다. 열람할 수 없는 객체와 모르는 객체는 구별하지 않는다. [로컬 글 응답](../src/server/federation/public.rs) · [이관 주소](../src/server/federation/legacy.rs)

## 디자인 — 나중에 native 후보

아직 일정이 없고, 어떤 항목도 지금 지원한다고 말하지 않는다. 모두 코어의 검증 경계(서명, 신원·소유권, audience, 저장·변경, 네트워크 정책) 안에서 구현해야 한다.

- **actor 수명주기**: 프로필 변경을 넘어 actor 삭제와 이동(`Move` 계열)까지. 완전한 `Move`(기존 팔로우·객체 이관)과 `Flag`(신고 전달) 전체를 약속하지는 않는다.
- **인용 허가 철회**: 이미 전달한 인용과 허가 전체의 주기적 재검증은 후속 범위다. [연합 안전 계약](architecture.md#federation-safety)

## 디자인 — 서버 WASM과 프런트엔드 확장

기본 제공 [isCat 패키지](../plugins/iscat/README.md)는 Wasmtime 작성 훅과 클라이언트 표시 코드를 함께 제공한다. 외부 서버에서 플러그인을 자동 설치하지 않는다. 독립 패키지에는 [플러그인 라이선스 예외](../PLUGIN-EXCEPTION.md)가 적용될 수 있다.

- 글 작성 훅은 제한된 UTF-8 입력·출력만 받는다. 검증·소유권·저장 판단은 코어에 남는다.
- 프런트엔드 확장은 화면에 이미 내려온 데이터를 렌더링하고 host가 승인한 API로만 동작한다. 권한의 원천이 되지 못하며 원격 문서 주소에서 자동 다운로드하지 않는다.
- 후보 예: `Article`·`Event`처럼 일반 글 본문 형식과 다른 object type의 전용 렌더링·상호 동작, 첨부가 본문의 전부인 `Video`·`Audio` 계열 object의 표시. 예시일 뿐 모든 type을 지원하기로 묶지 않는다.

## 명시적 제외

- Misskey의 Pages·Play 제품은 이식 대상에서 제외했다. AS `Page` object type과 Misskey의 페이지 기능은 다른 것이며, 위 목록의 `Page` 미지원은 전자에 관한 것이다. [제외 기록](decisions/20261113-compacted.md)
- 완전한 JSON-LD 처리·LD 서명·임의 컨텍스트 해석은 지원 범위가 아니다. [연합 안전 계약](architecture.md#federation-safety)

## 선택 설치: 아바타 장식

[아바타 장식](../plugins/avatar-decorations/README.md)은 기본으로 꺼져 있다. 승인한 서버에서 회원이 공개한 장식만 연합용 `POST /api/users/show`에 제공한다. [버터스콘 방식](https://github.com/ZerglingGo/misskey/blob/bscone/packages/backend/src/core/RemoteAvatarDecorationService.ts)으로 관리자 허용 목록의 HTTPS 서버에만 조회하며, 워커가 검증한 정지 이미지를 이용한다. 프로필을 읽을 때 외부 요청을 하지 않는다. `avatarDecorations`는 ActivityPub 표준 속성이 아니다. 버터스콘 기본 구현은 소프트웨어 이름이 `misskey`·`cherrypick`·`sharkey`인 서버를 지원하므로 상대 서버가 NyatiLake를 허용해야 역방향으로도 읽을 수 있다.
