# 소스 읽기 지도

처음에는 작성창에서 글 하나를 보내고 다른 브라우저의 홈에서 읽는 흐름을 따라가면 된다. 아래 함수 이름은 편집기에서 정의로 이동하거나 `rg -n 'fn create_as' src`처럼 검색할 수 있다.

## 먼저 열 파일

1. [main.rs](../src/main.rs)의 `main`에서 서버 빌드와 브라우저 빌드가 갈린다. 서버의 HTTP 경로 등록과 `web`·`worker` 역할별 기동은 [server/mod.rs](../src/server/mod.rs)의 `launch`에서 따라간다.
2. [ui/mod.rs](../src/ui/mod.rs)의 `Route`에서 화면 주소를 찾고, `App`과 `AppState`에서 화면 사이에 공유하는 상태를 확인한다. [models.rs](../src/models.rs)의 `CreateNote`와 `Note`는 작성 요청과 조회 결과를 나타낸다.
3. [api.rs](../src/api.rs)에서 화면이 호출하는 Dioxus server function을 찾는다. 여기서 위임한 서버 함수까지 이동해야 세션 검사와 실제 Diesel 쿼리가 보인다. 테이블·열 선언은 [schema.rs](../src/server/schema.rs), 제약과 인덱스를 만든 SQL은 [migrations](../migrations)에 있다.

연합 서버 탐색은 `launch`에서 연결한 [nodeinfo.rs](../src/server/federation/nodeinfo.rs)의 `discovery`가 문서 주소를 알리고, `document`가 사이트 설정과 로컬 계정 수를 읽는다. 반대 방향인 원격 서버 이름 조회는 [site_profile.rs](../src/server/federation/site_profile.rs)의 `node_name`이다.

SQL 변경은 [스키마](../src/server/schema.rs), [PostgreSQL 함수의 Diesel 선언](../src/server/sql.rs), 호출 모듈 순으로 읽는다. [Clippy 금지 목록](../clippy.toml)은 `sql_query`·`dsl::sql`·`batch_execute`를 막는다. 예외는 호출 위치의 `#[expect]`에서 이유와 바인딩을 확인한다. 예를 들어 [홈 과거 페이지](../src/server/posts/home.rs)의 `OlderHomeIds`는 인덱스별 `LATERAL` 조회를 직접 조립하되 값은 `push_bind_param`으로 보낸다.

## 글을 한 번 게시하면 어떤 일이 생기나

[작성창](../src/ui/composer.rs)이 입력을 승인하면 [게시 상태](../src/ui/composer/publishing.rs)가 첨부를 업로드하고 발송 계정과 같은 요청 ID로 `api::create_note`를 호출한다. [글 진입점](../src/server/posts.rs)의 `create`는 인증한 작성자와 요청 계정을 대조한다. [게시 트랜잭션](../src/server/posts/publication.rs)의 `create_as`가 입력을 준비하고 계정 행을 잠근 뒤 같은 작성자의 `request_id` 재시도를 처리한다. 새 요청이면 `create_locked`가 원글 열람 권한과 첨부 소유자를 확인하고 지정 수신자를 저장한다.

트랜잭션 끝의 두 호출은 서로 다른 독자에게 글을 전달한다.

- **원격 서버**로 보낼 글은 [outgoing.rs](../src/server/federation/outgoing.rs)의 `enqueue_note_created`에서 시작한다. [`audience::collect`](../src/server/federation/outgoing/audience.rs)가 현재 수신 범위를 고르고, [`activity::compose`](../src/server/federation/outgoing/activity.rs)가 발송할 활동을 만든다. 같은 DB 연결에 기록한 `federation_deliveries`를 [발송 워커](../src/server/federation/delivery/mod.rs)의 `dispatch_ready`가 읽고, `execute`가 [수신 자격](../src/server/federation/delivery/permit/mod.rs)의 `permitted`를 확인한 뒤 서명·전송한다. 수신지 선택을 바꿀 때는 [배달 회귀 테스트](../src/server/federation/delivery_tests/lease.rs)의 `dispatch_crash_retry_order_and_ack_recovery`와 [공개 글의 팔로워 배달 결정](decisions/20261121-public-follower-delivery.md)을 같이 읽는다.
- **접속 중인 로컬 독자**에게는 `emit_event`가 `outbox`에 변경을 남긴다. [events.rs](../src/server/events.rs)의 `dispatch`가 JetStream에 발행하고 `consume`이 실시간 변경으로 전달한다. 글 저장에 성공한 시점과 원격 서버 도착 또는 화면 갱신 시점은 각각 따로 관찰한다.

발송할 Note와 공개 Note 조회는 [`note_content::set_mentions`](../src/server/federation/note_content.rs)에서 `Mention` 태그를 만든다. 본문 멘션과 답글 상대만 포함하며 `cc`나 배달 대상 목록 자체를 멘션으로 바꾸지 않는다. [발송 수신자 쿼리](../src/server/federation/note_delivery_targets.sql)와 [워커 권한 검사](../src/server/federation/delivery/permit/mod.rs)의 `direct_note`·`poll_update`는 저장된 명시 답글 대상과 기존 원글 작성자 대체 규칙을 구분한다. 지정 공개는 [활동 조립](../src/server/federation/outgoing/activity.rs)의 `compose`에서 실제 지정 수신자만 주소와 태그로 쓴다.

글을 수정할 때는 [이력 화면](../src/ui/revisions.rs)에서 [글 수정](../src/server/posts/revisions.rs)의 `edit`로 이동한다. 현재 판 번호를 비교하고 이력·현재 글·라이브 이벤트·연합 발송을 한 트랜잭션에 저장한다. [발신 `enqueue_edited`](../src/server/federation/outgoing.rs)는 아직 자격이 있는 기존 수신지에만 수정본을 보낸다. 서명한 원격 작성자의 본문 변경은 [수신 처리](../src/server/federation/receive/edits.rs)의 `update`로 들어온다.

**지우고 다시쓰기**는 수정 이력을 추가하지 않는다. [내 글 메뉴](../src/ui/feed/note_menu.rs)에서 [작성창 상태](../src/ui/mod.rs)의 `open_redraft`를 거쳐 [원글 읽기](../src/server/posts/redraft.rs)의 `seed`를 호출한다. 전송 확인 뒤 `publish_locked`가 새 글 게시와 원글 삭제를 한 트랜잭션에서 처리한다. 작성 중 **먼저 지우기**만 `delete_original_locked`로 따로 들어간다. 두 경로 모두 원글 ID·판 번호·요청 ID로 중복 실행을 구분한다.

## 원격 글을 받으면 누가 볼 수 있나

[inbox.rs](../src/server/federation/inbox.rs)의 `receive_inner`에서 HTTP 입력과 서명을 검사하고 서명자의 actor를 확인한다. 이어 [receive.rs](../src/server/federation/receive.rs)의 `receive`가 수신 기록과 활동 처리를 한 트랜잭션으로 묶는다. [글 수신 `create_note`](../src/server/federation/receive/note.rs)는 소유자·형식과 중복을 검사하고, [수신 범위 검사](../src/server/federation/receive/note/authority.rs)의 `collect`와 `reply_target`이 주소와 원래 글의 권한을 확인한다. 팔로우와 리액션은 각각 [follow.rs](../src/server/federation/receive/follow.rs)와 [reaction.rs](../src/server/federation/receive/reaction.rs)에서 처리한다. 참조를 추가로 가져와야 할 경우 제어가 inbox로 돌아간다. 검증 순서나 권한을 바꾸기 전에는 [연합 안전 계약](architecture.md#federation-safety)을 확인한다.
원격 actor·글을 조회할 때와 수신 활동을 읽을 때 모두 [context.rs](../src/server/federation/context.rs)의 `parse`를 거친다. 모르는 확장 때문에 누락이 의심되면 `validate`에서 해당 정의가 고정 프로파일의 해석에 영향을 주는지 확인한다.

인용이 링크로만 보이면 [인용 수신](../src/server/federation/quotes.rs)의 `incoming`에서 원문 주소, `automatically_approves`에서 원문의 정책, `Proof::matches`에서 개별 허가의 대상 쌍을 확인한다. 원문이나 증표가 필요하면 트랜잭션 밖의 [inbox](../src/server/federation/inbox.rs)로 돌아간다. 저장 후에는 원문 열람 조건을 통과한 `renote`만 [상세 카드](../src/ui/public_note.rs)의 `SharedNote`로 간다.

브라우저 쪽에서는 [App](../src/ui/mod.rs)이 [stream_updates](../src/live.rs)로 SSE를 열고 홈·로컬 등 바뀐 영역을 표시한다. [FeedColumn](../src/ui/feed.rs)에서 `api::feed` 호출을 따라가면 [posts.rs](../src/server/posts.rs)의 `feed_as`에 도착한다. 홈 후보를 모으고 과거 페이지를 채우는 코드는 [home.rs](../src/server/posts/home.rs)에 있다. 누락된 글을 조사할 때는 후보 조회, 현재 사용자의 가시성·뮤트 조건, 실시간 구독 순으로 범위를 좁힌다. 연결 복구와 페이지 경계는 각각 [실시간 복구 테스트](../src/server/events/recovery_tests.rs)와 [홈 조회 테스트](../src/server/posts/home/tests.rs)에서 확인한다.

## 손보려는 기능에서 시작하기

| 궁금한 점 | 따라갈 코드 |
|---|---|
| 앱에서 열던 글과 프로필은 어디로 연결되는가? | [라우트와 WASM 경계](../src/ui/areas.rs), [칼럼과 브라우저 방문 기록](../src/ui/note_navigation.rs), [앱 프로필](../src/ui/app_profile.rs), [공개 화면](../src/ui/pages.rs)을 따라간다. [노트 ID 변환](../src/models/note_id.rs)은 화면 경로와 DB 키 사이의 경계다. |
| 모바일 하단 알림이 여는 화면은? | `/app/notifications`는 [앱 라우트](../src/ui/areas.rs)를 통해 [NotificationsColumn](../src/ui/feed.rs)을 연다. 검색 경로는 `/search` 그대로다. |
| 관리 탭·검색을 다시 여는 주소는? | [라우트](../src/ui/mod.rs)의 `Route::Admin`과 [관리 화면](../src/ui/admin.rs)이 선택된 섹션을 전달한다. [이모지 관리](../src/ui/admin/emojis.rs)의 `EmojiAdmin`은 하위 탭과 확정한 검색을 읽는다. 시간대 검색은 탐색이 아니라 [공용 입력](../src/ui/shared/search_select.rs)의 `SearchSelect`로, 선택한 값만 일반 설정 초안에 넣는다. |
| 운영자가 실패한 작업 하나를 다시 보내는 경로는? | [작업 모니터링](../src/ui/admin/monitoring.rs) → [안전한 오류 투영](../src/server/events/monitoring/failures.rs)의 `failures`·`failure` → [재예약](../src/server/events/monitoring/retry.rs)의 `reschedule`. HTTP 발송은 관리 요청이 아니라 [기존 워커](../src/server/federation/delivery/mod.rs)의 `claim`·`execute`가 맡는다. |
| 이관한 로컬 이모지까지 어디서 분류하는가? | [로컬 관리 화면](../src/ui/admin/emojis/local.rs) → [관리 서버](../src/server/emojis/admin.rs)의 `apply_categories`. [관리용 뷰](../migrations/2026-11-30-000050_emoji_category_explicit/up.sql)는 원격 행을 제외하고 같은 로컬 코드를 한 번만 표시한다. [피커 카탈로그](../src/server/emojis/catalog.rs)도 명시적으로 해제한 분류를 되살리지 않는다. |
| 작성창에서 멘션으로 누구에게 글을 보내는가? | [작성창과 공개 범위](../src/ui/composer.rs)의 `submit`에서 `mention_handles`로 본문을 검사하고, [커서의 자동완성](../src/ui/composer/autocomplete.rs)의 `completion_at`·`insert`가 `@`·`:이모지` 토큰을 바꾼다. 실제 수신자 검증은 [멘션 추출](../src/models/mentions.rs)과 [다이렉트 수신자 검증](../src/server/direct.rs)에서 한다. |
| 답글 초안의 멘션과 수신자는 어디서 결정하는가? | [글 투영](../src/server/posts/hydration.rs)의 `hydrate`가 `body_mention_handles`를 제공한다. [HTML 멘션 해석](../src/models/note_html/mentions.rs)의 `MentionTags::marked`가 짧은 `@이름` 링크와 원격 태그를 대조한다. [초안](../src/ui/composer/draft.rs)의 `ReplyDraft::for_note`가 자동 멘션을 넣고, 비공개 원글과 다른 범위를 고르면 `discard_generated_prefix`가 이를 뺀다. [게시](../src/server/posts/publication.rs)의 `create_locked`와 [수신자 검사](../src/server/direct.rs)의 `select`·`select_reply`가 대상과 알림을 결정한다. [연합 본문](../src/server/federation/outgoing/activity.rs)의 `shared_parent`는 원글 주소를 함께 보낼 수 있는지 확인한다. |
| 새 글의 기본 공개 범위는 어디에 저장하는가? | [개인 설정](../src/ui/settings.rs)의 `DefaultVisibilitySetting`에서 [서버 설정](../src/server/settings.rs)의 `update_default_visibility`로 저장한다. [작성창](../src/ui/composer.rs)에는 마지막 게시 범위와 계정 기본값만 적용하고 답글·다시쓰기의 초기값은 별도다. |
| 다른 기기에서 같은 덱을 어떻게 여는가? | [배치 타입](../src/models/deck.rs)의 `DeckLayout`·`widget_names` → [계정별 저장소](../src/server/settings/deck.rs)의 `get`·`save`. `save`는 계정과 판이 모두 맞아야 배치를 교체한다. [덱 화면](../src/ui/deck_order.rs)의 `DeckCard`가 칼럼을 그리고, 컨테이너 안의 각 위젯 키는 [표시기](../src/ui/deck_widgets.rs)의 `WidgetView`가 활성 카탈로그와 맞춘다. [모바일 탐색](../src/ui/shared/mobile_navigation.rs)은 데스크톱의 열 배치 대신 한 칼럼을 고르는 진입점이다. |
| 작성 중 붙여넣기·드롭한 파일은 어디로 들어가나? | [작성창](../src/ui/composer.rs)의 `paste`·`on_drop`·파일 입력 `onchange` → [클립보드·드롭](../src/ui/composer/transfer.rs) → [첨부](../src/ui/composer/attachments.rs) `add_files`. [게시 큐](../src/ui/composer/publishing.rs)의 `enqueue_publish`가 출발 칼럼과 요청·첨부·계정을 보관한다. `TransferStatus`는 그 출발 위치에 속한 전송만 표시한다. |
| 첨부 이미지는 어디서 가리고 확대하는가? | [노트 첨부](../src/ui/shared/note_attachments.rs)의 `NoteAttachments`가 공개된 이미지만 갤러리에 넣는다. 가린 상태에서는 [색 미리보기](../src/ui/shared/concealed_attachment.rs) `ConcealedAttachment`가 URL을 요청하지 않고 색을 그린다. 공개·앱 카드와 작성창 미리보기는 같은 [전체 화면 뷰어](../src/ui/shared/image_viewer.rs) `ImageViewer`를 쓴다. |
| 프로필 추가 정보와 고정글은 누가 바꿀 수 있나? | [추가 정보](../src/server/profile_fields.rs) `save`는 계정과 판을 확인한다. [고정글](../src/server/profile_pins.rs) `set`은 소유자·공개 범위를 확인한다. [featured](../src/server/federation/featured.rs) `refresh`·`change`가 원격 목록과 서명 활동을 로컬 순서에 반영한다. |
| 커서 위치의 계정·이모지 추천은 누가 그리나? | [자동완성](../src/ui/composer/autocomplete.rs)의 `use_completion_suggestions`가 계정을 조회하거나 서버 이모지와 Unicode 후보를 합친다. `SuggestionList`는 [커서 배치](../src/ui/composer/caret.rs)의 `use_caret_placement`를 써서 입력·스크롤·크기 변경을 따라간다. 선택하면 해당 토큰만 바뀐다. |
| 모바일 탐색과 계정 보안은 어디 있나? | [앱 셸](../src/ui/shared.rs)의 `AppShell`이 [모바일 탐색](../src/ui/shared/mobile_navigation.rs)과 사이드바를 구성한다. [로그인 폼](../src/ui/pages.rs)의 `AccountForm`은 [서버의 `login`](../src/server/auth.rs)이 비밀번호를 확인하고 요청한 경우에만 코드를 받는다. [계정 설정](../src/ui/settings.rs)에서 인증 앱을 등록하고 해제한다. |
| PC 계정 메뉴와 칼럼 설명은 어디서 바꾸나? | [앱 셸](../src/ui/shared.rs)의 `SidebarMore`와 `SidebarAccount`가 메뉴를 구성한다. 로고 옆 짧은 이름은 [사이트 설정](../src/server/site.rs)에서 읽는다. [칼럼 설명](../src/ui/shared/column_info.rs)의 `ColumnInfo`는 덱과 모바일 헤더에서 공유한다. |
| 규칙 번호와 링크는 어떻게 정해지나? | [공유 모델](../src/models.rs)의 `ServerRule`이 항목 ID를 보관하고 [정책 저장](../src/server/site.rs)은 관리자 지정 순서를 보존한다. [공개 규칙](../src/ui/legal.rs)의 `Rules`는 순서대로 번호를 붙이되 항목 링크에는 ID를 쓴다. |
| 타임라인 단축키와 이모지 선택기는 어디서 동작하나? | [타임라인](../src/ui/pages.rs)의 `use_timeline_shortcuts`가 현재 칼럼의 `j`·`k` 이동과 `n`을 처리하며 입력 중에는 받지 않는다. [이모지 선택기](../src/ui/shared/emoji_picker.rs)의 `EmojiCatalog`가 검색과 선택을 처리하고, [그룹](../src/ui/shared/emoji_picker/groups.rs)의 `custom_groups`·`unicode_groups`가 검색 전 펼침 상태를 유지한다. [고정·최근 기록](../src/ui/shared/emoji_picker/preferences.rs)의 `PickerPreferences`는 계정별 브라우저 저장소를 쓴다. |
| 연필 버튼이 보이는 조건은? | [작성창 액션](../src/ui/composer/plugin.rs)의 `use_attachment_actions`가 서버에서 승인된 액션을 읽고 `AttachmentActionButtons`가 버튼을 그린다. `AttachmentEditor`가 현재 초안에 묶인 편집기를 연다. [NyatiDraw 매니페스트](../plugins/nyatidraw/manifest.json)는 JS를 제공하지 않는다. |
| 알려진 원격 이모지의 이용 조건이 어디서 오는가? | [상세·가져오기](../src/server/emojis/known_remote.rs)의 `detail`에서 [보관된 AP 태그](../src/server/emojis/known_remote/attribution.rs)와 [Misskey 단건 조회](../src/server/emojis/remote_import.rs)의 `known_license`로 이어진다. 목록 조회와 네트워크 보완 조회는 별개다. |
| 관리자는 어디서 원격 이모지를 골라 복사하나? | [관리 진입점](../src/ui/admin/emojis.rs)의 `EmojiAdmin` → [원격·로컬 목록](../src/ui/admin/emojis/catalog.rs)의 `Catalog` → [가져오기 검토](../src/ui/admin/emojis/editor.rs)의 `SelectedEditor`. `import_known_emoji`는 선택한 서버·원본 코드와 관리자가 정한 로컬 코드를 구분한다. |
| 글 속 멘션은 어떤 프로필로 여나? | [본문 투영](../src/server/emojis/body.rs)의 `known_accounts_by_uri`와 [MentionTags](../src/models/note_html/mentions.rs)는 저장된 계정과 비로그인용 웹 주소를 구분한다. 로그인 사용자가 [본문 렌더러](../src/mfm_view.rs)의 원격 멘션을 누르면 [open_mentioned_profile](../src/api.rs)이 저장 여부를 확인하고 처음 보는 계정만 연합 조회한다. 프로필 GET은 저장된 계정만 읽는다. 주소를 직접 열어 미등록 계정을 만난 경우에는 [ProfileLookupError](../src/ui/profile_header.rs)가 수동 조회를 제공한다. |
| 알림에서 글이나 이모지가 빠졌나? | [글 조립](../src/server/posts.rs)의 `hydrate_notifications`가 열람 가능한 원글과 리액션을 모은다. [알림 화면](../src/ui/feed.rs)의 `NotificationsColumn`이 반응한 계정을, `NotificationNoteLink`가 원글 미리보기나 내용 경고 제목을 표시한다. |
| 누가 어떤 리액션을 달았는가? | 피드와 공개 글의 [ReactionPeople](../src/ui/feed/reaction_people.rs)이 선택한 이모지의 전체 식별자를 [참여자 조회](../src/server/posts/reaction_participants.rs)의 `list`로 보낸다. `page`는 페이지마다 원글 열람 가능 여부를 확인하고, 취소되지 않은 리액션만 읽는다. |
| 다른 사람이 내 글을 리노트하면 어디에서 알림이 생기나? | [로컬 `renote_local`](../src/server/posts.rs)과 [수신 `announce`](../src/server/federation/receive.rs)가 `notify`에 원글 ID를 넘긴다. 취소는 `retract_share_notice`가 같은 사람의 남은 공유를 확인한다. `NotificationsColumn`에서 원글을 연다. |
| 초대 링크 발급과 소비는 어디서 확인하는가? | [회원·초대 관리](../src/server/membership.rs)와 [가입 트랜잭션](../src/server/auth.rs)을 함께 읽는다. |
| 비밀번호를 바꿀 때 다른 세션은 어디서 폐기하는가? | [계정 설정](../src/ui/settings.rs)의 `ChangePasswordForm`에서 [비밀번호 변경](../src/server/auth/password.rs)의 `replace_password`까지 따라간다. |
| 가입 링크를 숨긴 뒤에도 가입을 막는 곳은 어디인가? | [방문자 화면](../src/ui/pages.rs)과 [관리 화면](../src/ui/admin.rs)은 같은 설정을 읽는다. [site.rs](../src/server/site.rs)가 설정을 저장하고 [auth.rs](../src/server/auth.rs)의 `register`가 트랜잭션 안에서 최초 관리자 지정과 일반·초대 가입 조건을 확인한다. |
| 리노트에서 원글과 공유자는 어디서 구분하나? | [피드 조립](../src/server/posts/hydration.rs)의 `hydrate`와 [묶음 조회](../src/server/posts/hydration/batches.rs)의 `append_renote_targets`가 열람할 수 있는 원글만 연결한다. [글 조회](../src/server/posts.rs)의 `read_thread`가 원글의 대화를 읽는다. 작성자 이미지는 [actor.rs](../src/server/federation/actor.rs)의 저장된 검증값을 한 번에 읽고, 조립 중 원격 서버에 요청하지 않는다. [앱 카드](../src/ui/feed.rs)와 [공개 카드](../src/ui/public_note.rs)는 원글 조작과 [리노트한 사람](../src/ui/shared/note_heading.rs)을 구분한다. |
| 글 카드의 버튼이나 이모지 크기는 어디서 바꾸나? | [공통 글 컴포넌트](../src/ui/shared.rs)에서 마크업을 찾고 [스타일시트](../assets/app.css)에서 대응하는 클래스를 찾는다. 본문 문법을 바꿀 때는 [공유 MFM crate](../crates/nyatilake-mfm/src/lib.rs)와 [화면 렌더러](../src/mfm_view.rs)를 함께 본다. 리모트 글의 HTML 원문은 [note_html.rs](../src/models/note_html.rs)의 `HtmlBody::parse`가 html5ever로 허용 부분만 타입 노드로 옮기고 크기·깊이·노드 예산을 쓴다. 예산을 넘은 글은 평문 렌더링으로 남는다. 화면은 같은 파일의 타입을 그대로 [HtmlBodyView](../src/mfm_view.rs)로 그리고, 조회 시 연결은 [emojis/body.rs](../src/server/emojis/body.rs)의 `Resolved.body`가 맡으며, 미리보기·검색용 평문 변환은 [body/html.rs](../src/server/emojis/body/html.rs)에 있다. |
| 본문 아래 유튜브 재생 블록은 어디서 다루나? | [youtube.rs](../src/ui/youtube.rs)의 `YoutubeEmbeds`가 본문 링크에서 영상 ID를 고르고 눌르기 전에는 아무것도 요청하지 않는 재생 덮개를 본문 아래에 둔다. 링크 자체는 그대로 두므로 본문 렌더러와 따로 본다. |
| 표시 이름의 이모지는 어디서 정해지나? | [emojis/name.rs](../src/server/emojis/name.rs)의 `for_accounts`·`apply`가 `Account.name_emojis`에 승인된 이름과 로컬 경로를 싣는다. [DisplayName](../src/ui/shared/display_name.rs)은 일치하는 조각만 이미지로 바꾸고, 찾지 못했거나 로드에 실패하면 shortcode를 남긴다. |
| 첨부의 저장 크기와 다운로드 크기는 어디서 정하나? | [첨부 처리](../src/server/media/note_attachment.rs)의 `process_note_attachment`가 뷰어와 별도 미리보기의 크기·인코딩을 정한다. [저장·전달](../src/server/media.rs)의 `upload`가 저장하고 `serve`·`serve_preview`가 같은 권한 검사 뒤 전달한다. [글 첨부](../src/ui/shared/note_attachments.rs)의 `NoteAttachment`는 `preview_url`이 없을 때만 뷰어를 미리보기로 쓴다. |
| 원격 이미지가 보이지 않을 때 어디서 확인하나? | [글 첨부](../src/server/federation/attachments.rs), [프로필](../src/server/federation/actor.rs), [이모지 아이콘](../src/server/emojis/icons.rs), [사이트 아이콘](../src/server/federation/site_profile.rs)에서 출처와 열람 조건을 확인한다. [remote_cache.rs](../src/server/remote_cache.rs)의 `get_or_fill`이 사본을 저장한다. [media.rs](../src/server/media.rs)의 `public_object_url`은 로컬 미디어와 원격 캐시에 같은 공개 기본 URL을 적용한다. [운영 가이드](queue-monitoring.md) |
| 원격 미디어가 CDN으로 리다이렉트되거나 같은 사진이 매번 전송되나? | [미디어 GET](../src/server/federation/network/media.rs)의 `download`가 이동·바이트·시간을 제한한다. [조건부 응답](../src/server/media/revalidate.rs)의 `stored`는 현재 읽기 권한을 확인한 뒤 객체 버전을 비교해 S3를 읽기 전에 304를 반환한다. |
| 설치된 패키지가 글을 어디서 변환하는가? | `create_as`와 `edit`가 [Wasmtime 호스트](../src/server/text_plugin.rs)의 `prepare`에서 작성자의 공개 속성에 맞는 모듈을 선택하고 `check_publication`에서 같은 조건인지 다시 검사한다. [isCat 매니페스트](../plugins/iscat/manifest.json)와 [게스트](../plugins/iscat/src/guest.rs)가 실제 입력과 결과를 연결한다. 원격 글의 [브라우저 표시](../src/ui/cat_display/browser.rs)는 `use_text`에서 현재 요청에 맞는 결과만 그린다. |
| 어떤 패키지가 프로필 필드를 수정할 수 있는가? | [프로필 설정](../src/ui/settings/profile.rs)의 `ProfileSettings` → [읽기·쓰기 API](../src/api/profile_extensions.rs) → [서버의 `editable_fields`와 `merge`](../src/server/settings/profile.rs) 순으로 본다. [설정 트랜잭션](../src/server/settings.rs)의 `update_fields`에서 계정 행을 잠그고 값과 Actor 갱신 발송을 함께 확정한다. |
| 관리자 대기열은 어디서 조회하나? | [서버](../src/server/events/monitoring.rs)의 `snapshot`은 관리자 권한 확인 후 DB와 기존 JetStream 소비자만 읽는다. [관리 화면](../src/ui/admin/monitoring.rs)의 `Monitoring`에서 갱신한다. |
| 개인 모양·글씨 크기와 화면 모드는 어디서 저장하나? | [설정 화면](../src/ui/settings.rs)의 `ThemeSettings`·`FontSizeSettings`는 `api::update_appearance_settings`, `DisplaySettings`는 `api::update_display_settings`를 호출한다. [서버](../src/server/settings.rs)의 `update_appearance`는 `account_appearance`를 upsert하고 `update_display`는 기존 계정을 갱신한다. 성공하면 폼 상태를 바꾸고 실패하면 폼에 오류를 남긴다. 다른 탭의 [App](../src/ui/mod.rs)은 `settings.updated`를 받아 다시 읽는다. |
| 글 상세의 시각은 어느 시간대로 보이나? | [서버](../src/server/site.rs)의 `validate_display_timezone`이 사이트 기본값을 검증한다. [시간 표시](../src/ui/time.rs)의 `use_display_timezone`은 초기 HTML에 사이트 값을 쓰고, 브라우저에서는 사용자의 시간대를 쓴다. `hover_time`은 글 시각의 UTC 오프셋까지 표시한다. |

## 기존 Misskey 데이터로 확인할 때

[이관 진입 SQL](../scripts/import-misskey.sql)에서 실행 순서를 찾고, 예전 ID와 글이 어떻게 변환되는지는 [identifiers.sql](../scripts/import-misskey/identifiers.sql)과 [notes.sql](../scripts/import-misskey/notes.sql)을 읽는다. 운영 덤프를 다룰 때의 격리와 검증 순서는 [이관 절차](cutover.md), 실제 원격 제품과 송수신을 확인하는 방법은 [연합 검증](federation-testing.md)에 있다.
