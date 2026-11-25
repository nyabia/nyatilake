# 연합 지원 범위

여기는 수신 측면의 현재 지원 목록이다. 합성·실 피어 검증 결과는 [제품별 실험](federation-testing.md)에 두고, 이 문서는 코드에서 확인되는 접수 경계만 다룬다. 미래 항목은 디자인 표시로 현재와 분리한다. 여기서 미지원은 처리 범위에 없다는 뜻이고, 제품 단위 제외는 명시적 제외 절에 따로 둔다.

## 현재 수신하는 활동

모든 수신은 [inbox.rs](../src/server/federation/inbox.rs)에서 먼저 media type·Host·요청 행의 digest를 확인하고, 이어서 actor 문서를 조회·검증해 얻은 키로 서명을 확인한 뒤, [receive.rs](../src/server/federation/receive.rs)의 `receive`가 활동 종류를 나눈다. 서명자 본인 활동만 받고(`actor`와 `id`의 출처를 함께 확인) 중복 receipt를 먼저 기록한다.

| 활동 | 접수 조건 | 소스 |
|---|---|---|
| Create | object가 JSON으로 내장된 `Note`·`Question`뿐. URI 문자열 참조만 오는 경우는 거부하고, `Article`·`Page`·`Event`·`Video`·`Audio` 같은 다른 object type은 글로 변환하지 않는다. 작성자는 서명 actor, 글 ID는 actor와 같은 출처. 활동과 object의 주소에서 공개·홈·팔로워·지정을 정한다. `name`과 `inReplyTo`가 있고 투표 작성자만 주소에 담긴 `Note` Create는 투표로 소비한다 | [receive.rs `create_note`](../src/server/federation/receive.rs) · [question.rs `receive_vote`](../src/server/federation/question.rs) |
| Update (actor) | object type이 `Person`·`Application`·`Service`이고 object ID가 서명 actor와 같을 때 프로필을 갱신한다. 남의 프로필 Update는 거부 | [receive.rs](../src/server/federation/receive.rs) |
| Update (Question) | 이미 보관된 `Question`이고 작성자가 서명 actor일 때만 집계·마감·집계 노출을 갱신한다. 보기 구성과 단일·복수 선택 구분이 같고, 타임스탬프가 있으면 저장된 최신 값보다 새로워야 한다. 일반 `Note`의 편집은 지원하지 않는다 | [question.rs `update`](../src/server/federation/question.rs) |
| Announce | 활동과 원문이 각각 공개 또는 홈이어야 한다. 원문이 홈이면 리노트 역시 홈으로 저장한다. 삭제된 글이나 순수 리노트는 원문으로 받지 않는다. 아직 저장하지 않은 원문은 로컬에서 팔로우한 actor의 Announce에 한해 조회한다. | [receive.rs `announce`](../src/server/federation/receive.rs) |
| Delete | object가 서명자의 저장된 글(같은 출처, `federation_objects`의 소유 행)일 때만 삭제로 반영한다. actor 자신의 삭제는 처리하지 않는다. 처리한 삭제는 저장 기록에 `Tombstone`(`formerType: Note`)을 남긴다. ID를 참조한 Delete만 받고 단독 `Tombstone` 객체는 받지 않는다 | [receive.rs `delete_note`](../src/server/federation/receive.rs) |
| Follow | 로컬 계정에 대한 팔로우 요청. 잠긴 계정은 승인 전까지 대기 | [receive.rs `follow`](../src/server/federation/receive.rs) |
| Accept / Reject | Accept는 로컬 계정이 보낸 대기 중인 Follow를 수락으로만 바꾼다. Reject는 보낸 Follow 요청에 대응하고, 대응하는 관계가 이미 있으면 함께 삭제한다 | [receive.rs `accept` · `reject`](../src/server/federation/receive.rs) |
| Undo | 저장한 Announce(공유 삭제), Like·EmojiReact(반응 삭제), Follow(관계·대기 삭제)의 취소만. 내장 object의 actor와 원래 행위자를 대조한다. Misskey의 계정 쌍형 Follow 취소는 서명자가 내장한 object에 그 형식이 명시된 경우에만 별도 해석한다 | [receive.rs `undo`](../src/server/federation/receive.rs) |
| Like · EmojiReact | 열람 가능한 글에 대한 반응. `Like`는 내용이 없으면 기본 하트로 저장되고, 둘 다 허용된 이모지 이름 하나를 담을 수 있다. 커스텀 이름은 `Emoji` tag와 라벨이 맞아야 하고, 아이콘은 해당 `Emoji`의 identity에서 얻는 권한(identity가 없으면 발행 actor)이 발행 actor와 같은 출처일 때만 신뢰해 보관한다 | [receive.rs `like` · `incoming_reaction`](../src/server/federation/receive.rs) |

참조 경로는 별도다. 답글의 부모나 Announce의 원문을 처음 받을 때 [reference.rs](../src/server/federation/reference.rs)에서 원래 주소를 조회한다. `Note`·`Question`이고 object ID가 조회 URL과 같으며 작성자 출처가 일치해야 한다. 답글 부모 조회는 `Public`이 `to`에 있는 글만, Announce 원문 조회는 `Public`이 `cc`에 있는 홈 글까지 받는다. 참조만으로 원글을 독립 타임라인 항목으로 올리지 않는다.

actor 조회([actor.rs `verify_person`](../src/server/federation/actor.rs))는 `Person`·`Service`·`Application`·`Group`·`Organization`을 같은 일반 계정으로 보관한다. `Group`·`Organization`에 포럼·중재 같은 별도 제품 의미를 붙이지는 않는다. 글 첨부는 수신 시 별도 기능으로 [attachments.rs](../src/server/federation/attachments.rs)가 같은 조회 경계에서 읽고 캐시한다.

인용은 원문 인식과 표시 범위만 지원한다. `quote`·`quoteUri`·`quoteUrl`·`_misskey_quote`의 https 주소를 인식해 원문이 보관되어 있고 허락되면 인용으로 연결하고, 아니면 본문에 링크를 남긴다. [quotes.rs `incoming`](../src/server/federation/quotes.rs) 로컬 원문은 허락 시 `QuoteAuthorization` 주소를 내보낸다([quotes.rs `decorate`](../src/server/federation/quotes.rs)). 상대 서버의 인용 허가 문서를 조회·검증하거나 상태(revocation)를 주고받지는 못하므로, 이것은 링크 폴백과 로컬 발신까지의 지원이지 완전한 원격 인용 프로토콜이 아니다. Mastodon 쪽 확인 절차는 [제품별 실험](federation-testing.md)에 있다.

## 모르는 것과 응답 코드

- 모르는 확장 속성은 내용이 아니라 데이터로 남는다. 고정 프로파일은 원격 `@context`를 가져오지 않고 해석하고, 정의되지 않은 일반 필드는 무시한다. 의미를 재정의하는 용어와 미등록 컨텍스트만 거부한다. [context/extensions.rs](../src/server/federation/context/extensions.rs) · [확장 처리 결정](decisions/20261125-activitystreams-extensions.md)
- 프로파일에 없는 활동 type과 object type은 지원 목록에 없는 것으로 처리한다. 제3자 어휘 전체를 열거하지는 않는다. 예: `Move`, `Flag`, `QuoteRequest`를 비롯한 나머지는 `unsupported activity`로 거부한다. [receive.rs](../src/server/federation/receive.rs)
- HTTP 응답은 코드에 있는 그대로다. 처리·검증 실패(media type, Host, 서명, 컨텍스트, 소유권, 미지원 종류)는 400, 일시 장애는 503, 25초 초과에는 408, 연합 비활성 시 수신함은 404, 접수 성공은 202다. 202는 핸들러가 요청을 받아들여 처리했음을 뜻하고, 중복·무효 작업은 저장 변경 없이도 202다. 상대 화면 반영은 따로 관찰한다. [inbox.rs](../src/server/federation/inbox.rs)

## 디자인 — 나중에 native 후보

아직 일정이 없고, 어떤 항목도 지금 지원한다고 말하지 않는다. 모두 코어의 검증 경계(서명, 신원·소유권, audience, 저장·변경, 네트워크 정책) 안에서 구현해야 한다.

- **일반 Note Update**: 소유자가 보낸 `Note` 편집을 집계 기준과 삭제·취소 경계를 유지해 적용하는 방향. 현재는 Question·actor만 갱신한다.
- **actor 수명주기**: 프로필 변경을 넘어 actor 삭제와 이동(`Move` 계열)까지. 완전한 `Move`(기존 팔로우·객체 이관)과 `Flag`(신고 전달) 전체를 약속하지는 않는다.
- **인용 허가 원격 교환**: 상대의 `QuoteAuthorization`을 조회·검증하고 상태를 갱신해, 지금 링크로 남는 원격 인용을 카드로 만드는 방향. [FEP-044f](https://w3id.org/fep/044f) 표현과 Misskey 호환의 동의 의미를 함께 지켜야 한다. [연합 안전 계약](architecture.md#federation-safety)

## 디자인 — 서버 WASM과 프런트엔드 확장

서버 쪽 WASM과 프런트엔드 확장은 아직 존재하지 않는 기능이고 지금 사용 가능한 플러그인이 없다. [플러그인 예외 초안](../PLUGIN-EXCEPTION.md)은 발효 전이다.

- 서버 WASM은 host가 열 수 있게 한 타입 있는 검증·투영만 허용할 후보로 둔다. 원문 JSON을 그대로 보관·신뢰하는 통로는 만들지 않는다. 검증·소유권·저장 판단은 코어에 남는다.
- 프런트엔드 확장은 화면에 이미 내려온 데이터를 렌더링하고 host가 승인한 API로만 동작한다. 권한의 원천이 되지 못하며 원격 문서 주소에서 자동 다운로드하지 않는다.
- 후보 예: `Article`·`Event`처럼 일반 글 본문 형식과 다른 object type의 전용 렌더링·상호 동작, 첨부가 본문의 전부인 `Video`·`Audio` 계열 object의 표시. 예시일 뿐 모든 type을 지원하기로 묶지 않는다.

## 명시적 제외

- Misskey의 Pages·Play 제품은 이식 대상에서 제외했다. AS `Page` object type과 Misskey의 페이지 기능은 다른 것이며, 위 목록의 `Page` 미지원은 전자에 관한 것이다. [제외 기록](decisions/20261113-compacted.md)
- 완전한 JSON-LD 처리·LD 서명·임의 컨텍스트 해석은 지원 범위가 아니다. [연합 안전 계약](architecture.md#federation-safety)
