# 2026-11-13 핵심 결정 통합본

초기 결정 [20261113-C02](#20261113-c02), [C03](#20261113-c03), [C05](#20261113-c05), [C06](#20261113-c06)을 보존한다. 대체된 [C01](pending-compaction.md#20261113-c01)과 [C04](pending-compaction.md#20261113-c04)는 원래 ID에서 후속 결정을 찾을 수 있다.

<a id="20261113-c02"></a>
<a id="state-and-events"></a>

## 20261113-C02 · PostgreSQL 원본과 NATS 전달

상태는 `implemented`다. 타이머 기반 피드 조회와 KV에 전체 타임라인을 적립하는 방식을 배제했다.

**결정:** PG가 계정·글·관계·권한·첨부 메타데이터와 작업 진행의 기준이다.
글 변경과 outbox를 같은 트랜잭션에 기록한다. NATS JetStream은 작업 전달,
Core는 실시간 신호, KV는 재연결·누락 복구를 위한 revision 공유에 사용한다.
웹은 SSE로 변경을 받는다. 초기 WebSocket 호환 API의 지원 범위 변경은 [교체 결정](20261119-in-place-replacement.md)에 기록했다.

**이유·제약:** MQ·실시간 전달·작은 공유 상태를 NATS에 모으면서도 DB의 관계·트랜잭션을 대체하지 않는다.
KV에 전체 타임라인이나 범용 Redis 자료구조를 흉내 내지 않는다. 신호 누락은 원본 재조회로 복구한다.
영속 작업은 상태 반영 뒤 ACK하고 중복·재시도에 대응한다. 외부 HTTP 전송의 exactly-once는 보장하지 않는다.
작업·버퍼·재시도에 상한을 두며 DB outbox의 주기적 인계는 브라우저 폴링과 구분한다.

코드: [게시 트랜잭션](../../src/server/posts/publication.rs), [이벤트](../../src/server/events.rs),
[연합 전달](../../src/server/federation/delivery/mod.rs), [브라우저 갱신](../../src/live.rs).

<a id="20261113-c03"></a>
<a id="federation-boundary"></a>

## 20261113-C03 · 연합 직접 구현과 입력 경계

상태는 `implemented`다. 임의 원격 JSON-LD context 조회와 저수준 암호 연산 자체 구현을 배제했다.

**결정:** ActivityPub의 활동 처리·저장·전달 정책은 직접 구현하고,
HTTP·서명·암호·JSON 처리는 기존 라이브러리를 재사용한다.
임의 원격 context를 순회하지 않고 고정된 ActivityStreams profile을 해석한다.
서명, canonical ID·키 소유권, 객체를 변경할 권한을 각각 확인한다.
입력·참조 조회·동시 처리 예산과 DNS 검증에 묶인 실제 연결을 적용한다.

**이유·제약:** 원격 표현의 저장과 내부 모델을 직접 통제하면서 위험한 저수준 처리는 재발명하지 않는다.
현재 inbox는 요청 안에서 검증하고 actor·receipt·활동 적용을 한 트랜잭션으로 완료한 뒤 202를 반환한다.
비동기 접수 큐에 넣기만 하고 성공 응답하는 구조로 설명하지 않는다.
원격 Follow는 Accept 후 관계로 인정한다. 로컬·원격 글은 공통 열람 경계를 사용하며,
과거 글의 자동 재배달 여부를 이유로 팔로워의 소급 열람을 금지하지 않는다.
현재 관계에 따른 열람과 과거 원격 데이터의 확보 여부는 다른 문제다.
중복 활동이 객체의 공개 범위를 바꾸거나 삭제·취소된 상태를 되살려서는 안 된다.
전체 JSON-LD나 모든 AP 활동을 지원하는 구현은 아니며 미지원 범위를 명시한다.

코드: [inbox](../../src/server/federation/inbox.rs), [수신](../../src/server/federation/receive.rs),
[외부 연결](../../src/server/federation/network.rs), [공통 열람](../../src/server/note_access.rs).
수정된 취약점에서 가져온 조건은 [연합 안전 계약](../architecture.md#federation-safety)에 연결한다.

<a id="20261113-c05"></a>
<a id="mfm-parser"></a>

## 20261113-C05 · 공유 Rust MFM 라이브러리

상태는 `implemented`다. 서버와 클라이언트에 서로 다른 파서를 두는 방식을 배제했다.

**결정:** MFM의 문법·AST·텍스트 추출·안전한 HTML 출력을 별도 Rust crate로 제공하고
서버와 WASM에서 공유한다. 파서는 winnow 조합기를 사용하며 Dioxus 렌더링은 앱에 둔다.
게시 원문 MFM을 보존하고 AST·검색용 텍스트는 파생물로 다룬다.

**이유·제약:** 문법 기반 처리에 검증된 파서 도구를 재사용하고, SSR·미리보기·게시 후 표시의
해석이 갈라지지 않게 한다. 별도 JS 파서나 서비스로 분리하지 않는다.
깊이·노드·입력량을 제한하며 아직 지원하지 않는 문법은 원문 텍스트로 남긴다.
이 결정은 파서 경계에 관한 것으로 전체 Misskey MFM 호환 완료를 뜻하지 않는다.

코드: [MFM crate](../../crates/nyatilake-mfm/src/lib.rs),
[문법](../../crates/nyatilake-mfm/src/parser.rs), [UI 렌더러](../../src/mfm_view.rs).

<a id="20261113-c06"></a>
<a id="user-experience"></a>

## 20261113-C06 · 화면과 작성 흐름

상태는 `implemented`다. 여러 창을 관리하는 Misskey식 UI를 배제했다.

**결정:** 메인 → 별도 로그인 → 앱 흐름을 두고, 공개 글·프로필·정책 페이지를 제공한다.
앱은 덱과 1칼럼, 접히는 내비게이션, 내비게이션의 새 글 모달을 지원한다.
사용자 설정은 URL을 가진 앱 화면이다. 서버 소개·정책은 관리자가 입력한 값만 표시하며
빈 값은 숨긴다. 규칙·약관·개인정보처리방침 본문은 별도 페이지에 둔다.

**이유·제약:** 덱의 읽기 흐름을 유지하면서 Misskey식 다중 창 시스템과 장식용 제목을 옮기지 않는다.
초안과 읽던 위치를 유지하고 덱의 여러 칼럼이 데이터·실시간 연결을 공유한다.
Play·Pages는 이식 대상에서 제외했다. 첨부 제품 경계의 후속 선택은 [교체 결정](20261119-in-place-replacement.md)에 있다.
큰 UX 변경은 화면·흐름 mock으로 사용자와 검토한다.

코드: [화면](../../src/ui/pages/timeline.rs), [작성 모달](../../src/ui/composer.rs),
[정책](../../src/ui/legal.rs), [관리](../../src/ui/admin.rs).
