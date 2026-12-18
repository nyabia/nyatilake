# 웹 API

웹은 같은 origin의 Dioxus server function과 세션 쿠키를 사용한다. 아래 경로는 자체 웹의 현재 인터페이스다. 외부 서버는 [ActivityPub 경로](../README.md#연합-경계)를 사용한다. 전체 파라미터는 [기능별 서버 함수](../src/api), 응답의 필드와 직렬화 형식은 [기능별 모델](../src/models)과 [인증·운영·확장 계약](../src/contracts)에서 확인한다.

[미디어 파일](../CORE_PRINCIPLES.md#미디어-조회)은 주소를 알면 로그인 없이 읽는다. `S3_PUBLIC_BASE_URL`이 비면 앱이 전달하고 설정하면 서명 없는 객체 URL을 제공한다. 아래 앱 경로는 직접 제공 시 해당 객체로 이동한다. 글·목록·관리 API의 권한은 파일 GET에 적용하지 않는다.

| 동작 | 경로 | 권한과 결과 |
|---|---|---|
| 서버 정보·공개 피드 | `GET /api/site`, `GET /api/public-preview` | 로그인 없이 서버 정보와 최신 공개 글을 조회한다. 서버 정보의 `software_url`은 공개 홈의 제품 링크에 적용된 주소다. 피드는 최대 여섯 개를 반환하고 공개 홈에는 그중 두 개까지 표시한다. 비로그인 앱 주소는 공개 홈으로 이동한다. |
| 서버 규칙 | `GET /api/site/rules`, `POST /api/admin/site` | 공개 조회는 기존 안내문 `introduction`과 순서 있는 `entries`를 반환한다. 항목은 `id`(UUID v4), `text`(필수, 최대 300자), `hint`(선택 설명, 최대 2,000자)다. 관리자는 `group: "policies"`로 기존 `input.rules` 안내문과 `input.rule_entries`를 함께 저장한다. 항목은 최대 64개, 본문·설명 합계 32 KiB다. 항목 배열을 생략하면 기존 목록을 보존하고 `[]`이면 목록만 비운다. 이전 `GET /api/site/policy?kind=rules`는 읽을 수 있는 평문을 반환한다. |
| 소프트웨어 링크 설정 | `GET /api/admin/site`, `POST /api/admin/site` | 관리자가 서버 일반 설정의 `input.software_url`에 인증 정보 없는 HTTP(S) 절대 주소를 최대 2,048바이트까지 지정한다. 빈 문자열로 저장하면 기본 주소로 돌아간다. 생략하거나 `null`을 보내면 기존 값을 유지한다. 조회 결과가 `null`이면 기본 주소를 사용 중이다. |
| 사이드바 짧은 이름 | `GET /api/site`, `GET /api/admin/site`, `POST /api/admin/site` | 서버 일반 설정의 `input.short_name`은 로컬 UI 전용이다. 앞뒤 공백을 제외해 최대 24자이고 제어 문자를 허용하지 않는다. 빈 문자열은 기본 표시 `NyatiLake`로 되돌리고, 생략한 기존 클라이언트는 값을 바꾸지 않는다. 정식 서버 이름·계정 주소·연합 응답은 바뀌지 않는다. |
| 서버 아이콘 | `POST /api/admin/site/icon`, `POST /api/admin/site/icon/reset`, `GET /site-icon/{version}` | 관리자가 같은 origin에서 정지 PNG·JPEG·WebP 한 장을 파일 스트림으로 전송한다. 한도는 4 MiB와 서버 업로드 한도 중 작은 값이다. 중앙 정사각형을 128×128 PNG로 변환한다. 업로드·초기화 응답과 `GET /api/site`의 `icon_url`이 현재 공개 경로이고 미설정이면 `null`이다. 교체할 때마다 주소가 바뀌며 원래 파일은 공개하지 않는다. |
| 피커 그룹 바로가기 | `GET /api/emojis/groups`, `GET /api/emojis/group?category=…&after=…` | 첫 경로는 비어 있지 않은 공개 커스텀 그룹의 `category`와 대표 코드 `first_name`을 본문 순서로 반환한다. 마지막 `category: null`은 분류 없음이다. 두 번째 경로에서 `category`를 생략하면 분류 없는 이모지만, `after`를 생략하면 해당 그룹의 첫 32개까지 반환한다. 기존 이름·별칭 검색은 `GET /api/emojis`를 쓴다. |
| 서버 표시 시간대 | `POST /api/admin/site`, `GET /api/site` | 관리자는 `input.display_timezone`에 `Asia/Seoul` 같은 IANA 시간대 이름을 지정한다. 기본값은 `UTC`다. SSR은 이 값으로 상세 시각을 표시하고, 브라우저가 활성화되면 해당 기기의 시간대로 표시한다. 글의 타임스탬프는 바뀌지 않는다. |
| 설치한 PWA 열기 | `GET /launch` | 세션이 유효하면 `/app`, 비로그인이면 서버 소개 `/`로 307 응답한다. 시작 주소의 응답은 캐시하지 않는다. |
| 공개 가입 | `POST /api/signup` | 같은 origin의 `username`, `password`와, [캡챠](signup-captcha.md)가 설정된 경우 `captcha`를 받는다. 외부 공급자는 `{revision, token}`, 가입 퀴즈는 아래의 채점 결과를 그대로 보낸다. 최초 설치에서는 처음 성공한 일반 가입만 관리자와 세션을 만든다. 이후에는 수동 가입 설정과, 구성된 경우 용량 제한이 모두 허용해야 한다. 응답의 `is_admin`이 실제 역할이다. 닫힌 가입은 403, 중복 아이디는 409다. `POST /api/admin/site`의 `input.registration_open`을 생략하면 수동 설정을 유지한다. 선택 필드 `group`은 `general`·`policies`·`storage`이며, 생략하면 전체 설정을 갱신한다. |
| 로그인·로그아웃 | `POST /api/login`, `POST /api/logout` | `username`, `password`와 선택적 6자리 `code`를 받는다. 올바른 비밀번호에 OTP가 필요하면 `428`: 실패가 아니며 같은 자격 증명과 `code`로 다시 요청한다. 잘못된 자격 증명·코드는 `401`, 반복 실패 일시 제한은 `429`와 `Retry-After`(초)다. 성공할 때만 계정과 세션 쿠키를 발급한다. |
| 내 비밀번호 변경 | `POST /api/settings/password` | 로그인한 사용자가 같은 origin에서 `current_password`, `new_password`를 제출한다. 새 비밀번호는 12자 이상, UTF-8 기준 1,024바이트 이하다. 성공하면 모든 이전 세션을 폐기하고 응답 쿠키로 새 세션을 발급한다. 기존 SSE 연결은 30초 주기의 세션 확인에서 만료를 감지한다. 인증 앱 설정은 유지한다. |
| 내 2단계 인증 상태·등록 | `GET /api/settings/authenticator`, `POST /api/settings/authenticator/begin`, `POST /api/settings/authenticator/enable` | 로그인한 사용자의 상태 조회는 활성 여부만 반환한다. 같은 origin에서 `current_password`로 등록을 시작하면 새 설정 키를 한 번 받는다. 같은 세션에서 `code`를 제출해 확인하기 전에는 로그인 방식이 바뀌지 않는다. 활성화한 키는 다시 조회할 수 없다. |
| 내 2단계 인증 해제 | `POST /api/settings/authenticator/disable` | 같은 origin에서 `current_password`와 새 `code`를 함께 확인한다. 활성화·해제한 세션은 유지하고 다른 로그인 세션은 종료한다. |
| 멘션 자동완성 | `GET /api/mentions/suggestions?query` | 로그인한 사용자가 이름이나 `이름@서버앞부분`으로 최대 8개 계정을 찾는다. 각 항목은 `username`, `display_name`, 사진 표시에 필요한 `avatar`를 담는다. 차단·뮤트·정지 계정과 차단된 서버를 제외한다. 추천을 위해 외부 서버에서 사진을 가져오지 않는다. |
| 글 속 멘션 | `Note.html`, `Note.mfm_mention_urls` | HTML 멘션은 선언된 `Mention`의 URL 또는 명시적 멘션 라벨을 저장된 계정과 대조해 연결한다. MFM은 원문을 그대로 그린다. `mfm_mention_urls`는 미등록 원격 핸들에서 원문 HTML의 웹 프로필 주소로 가는 비로그인용 대응표이며, 비었으면 생략한다. 계정명·서버가 일치하는 링크가 없으면 외부 주소를 추측하지 않는다. Actor ID와 웹 주소는 같을 필요가 없으며, 이 표시 규칙은 수신자 목록을 바꾸지 않는다. |
| 멘션의 계정 사진과 서버 아이콘 | `Note.mention_media`, `RenotePreview.mention_media`, `ProfileView.mention_media` | 글·인용·프로필 소개에서 `accounts`는 멘션에 대응하는 핸들과 선택적인 `avatar_url`을, `site_icons`는 캐시된 아이콘이 있는 도메인을 담는다. 정보가 없으면 해당 필드는 생략한다. 계정 사진과 서버 아이콘은 별개이며, 사진이 없어도 멘션 링크는 유지된다. |
| 메일 사용 여부·가입 인증 | `GET /api/auth/email`, `POST /api/signup/email` | `enabled`와 `signup_required`를 확인한다. 가입 인증이 필요할 때 `username`, `address`, 초대 가입이면 `invitation`을 보내 `challenge` 문자열을 받는다. 가입 확인 서비스가 켜져 있으면 코드 발송 전에 `captcha`를 검증한다. 외부 CAPTCHA의 확인 결과는 같은 정책에서만 재사용하며 가입 퀴즈는 최종 가입에도 통과 증명을 보낸다. 공개·초대 가입 요청에 `email_proof: {challenge, code}`를 더한다. 아이디와 초대가 일치해야 하며, 확인 전에는 가입되거나 초대가 소진되지 않는다. |
| 이메일 관리 | `GET /api/settings/email`, `POST /api/settings/email/begin`, `POST /api/settings/email/verify`, `POST /api/settings/email/remove` | 로그인한 본인 전용이다. 변경은 `expected_account`와 `address`로 시작해 `proof: {challenge, code}`로 확인한다. 해제는 `expected_address`를 보낸다. 확인·해제 시 현재 `current_password`와 설정한 경우 OTP `code`가 필요하다. |
| 비밀번호 재설정 | `POST /api/auth/forgot-password`, `POST /api/auth/reset-password` | `address`를 보내면 등록 여부와 무관하게 임의의 확인 요청 ID를 받는다. 재설정은 `proof: {challenge, code}`, `new_password`, 인증 앱을 쓰는 경우 OTP `code`를 받는다. 메일 코드는 12자리이며 15분 안에 사용해야 한다. 성공하면 기존 세션을 모두 폐기하며 자동 로그인하지 않는다. |
| 회원 목록 | `GET /api/admin/members?after&q&filter` | 관리자만 로컬 회원의 가입 시각과 상태를 확인한다. 계정명 순으로 최대 30명씩 읽는다. `q`는 아이디·표시 이름 검색어, 선택적 `filter`는 `admins`, `bots`, `suspended` 중 하나다. |
| 회원 관리 | `GET /api/admin/members/{id}`, `POST /api/admin/members/{id}` | 관리자 전용으로 로컬 회원의 유효 세션 수와 최근 관리 기록 20개를 조회한다. 같은 출처에서 `action`에 `suspend`, `restore`, `sign-out`을 보낸다. 정지·강제 로그아웃은 모든 세션과 진행 중인 계정 확인 코드를 폐기한다. 본인과 다른 관리자는 변경할 수 없다. |
| 글·계정 신고 | `POST /api/reports` | 로그인 회원이 볼 수 있는 `note_id` 또는 `target_account_id` 한 가지와 `reason`(1~1,000자)을 보낸다. 자신이나 중복 접수 중인 대상을 신고할 수 없다. 24시간에 최대 10건이며 원격 서버에는 전달하지 않는다. |
| 신고 처리 | `GET /api/admin/reports?status&before`, `GET /api/admin/reports/{id}`, `POST /api/admin/reports/{id}` | 관리자만 접수(`open`)·처리 완료(`resolved`)·기각(`dismissed`)·전체(`all`)를 조회한다. 접수 상태에서 같은 출처로 `status`에 `resolved` 또는 `dismissed`를 보내 처리한다. 신고 자체가 원문 열람권을 부여하거나 계정을 정지하지 않는다. |
| 작업 추이 | `GET /api/admin/queues/history`, `GET /api/admin/monitoring/peer-history?authority=…` | 관리자가 최근 두 시간의 2분 간격 작업 표본과 24시간 시간대별 송수신을 조회한다. `authority`를 생략하면 전체 연합 서버를 합산한다. |
| 날씨 | `GET /api/weather` | 로그인한 회원만 조회한다. [패키지](../plugins/weather/README.md) 승인·설정에 따라 서버가 지정한 대표 지역 정보를 반환한다. |
| 아바타 장식 | `GET`·`POST /api/settings/avatar-decoration`, `GET /avatar-decoration/{account}/{version}`, `POST /api/users/show` | 설정은 본인 전용이며 변경 시 `account_id`, `preset`, `publish`를 보낸다. 연합을 켠 서버는 [선택 설치한 장식](../plugins/avatar-decorations/README.md)의 공개 정보에 한해 익명 `username` 조회를 허용한다. |
| 작업 상태 | `GET /api/admin/queues` | 관리자 전용 읽기. 연합 발송 대기·재시도·임대·최근 실패, 이벤트 발행 대기와 두 JetStream 소비자의 상태를 반환한다. 소비자를 조회할 수 없으면 해당 값은 `null`이다. |
| 작업 오류와 재시도 | `GET /api/admin/queues/failures?before=…`, `GET /api/admin/queues/failures/{sequence}`, `POST /api/admin/queues/retry` | 관리자 전용. 실패·재시도 중인 발송을 작업 번호의 역순으로 30개씩 조회한다. 상세는 재예약이나 발송 완료 뒤에도 보관 기간 안에는 현재 상태를 반환한다. 재시도는 같은 origin에서 조회한 `sequence`, `generation`을 보낸다. 성공은 **다시 예약됨**을 뜻한다. 상태 충돌이나 후속 발송으로 재시도가 불가능하면 409다. |
| 로컬 이모지 분류 | `GET /api/admin/emojis`, `GET /api/admin/emojis/category-counts`, `GET /api/admin/emojis/category-members`, `POST /api/admin/emojis/batch-category` | 관리자 전용. 목록은 `after` 커서와 검색 `q`, `category` 또는 `uncategorized`를 지원한다. 일괄 변경은 `names`와 `category`를 보내며 `null`이면 미분류가 된다. 한 요청에 포함한 이름은 함께 반영되거나 모두 취소된다. 원격 원본과 이미지 파일은 변경하지 않는다. |
| 설치한 확장 관리 | `GET /api/admin/extensions`, `POST /api/admin/extensions/state` | 관리자만 설치된 패키지의 digest, 기능 그룹, 연합 속성과 활성 상태를 본다. 상태 변경은 같은 origin에서 `id`, 조회한 `digest`, 새 `enabled` 값을 보낸다. 다른 버전을 보던 화면으로 새 버전을 켤 수 없다. |
| 가입 캡챠 | `GET /api/signup/captcha`, 관리자 `GET`·`POST /api/admin/extensions/signup-captcha` | 공개 응답은 사용 안 함·외부 위젯·가입 퀴즈·사용 불가를 구분한다. 관리자만 제공자·공개 사이트 키를 변경한다. 선택했지만 검증할 수 없으면 가입은 실패하고, 로그인이나 기존 세션에는 영향을 주지 않는다. |
| 가입 퀴즈 채점·교체 | `POST /api/signup/captcha/verify`, `POST /api/signup/captcha/redraw` | 같은 출처에서 채점은 `{revision, challenge_id, answers}`를, 교체는 `{challenge_id}`를 보낸다. 채점 기회는 문제 세트당 한 번이다. 정답이면 `{revision, challenge_id, token}`을 반환한다. 이 증표는 같은 가입 세션과 설정에서만 유효하며, 문제를 교체하거나 만료되면 쓸 수 없다. 가입 성공 시 한 번 소비된다. |
| 관리자 노드 상태·가입 용량 | `GET /api/admin/operations/status?id&digest&point`, `POST /api/admin/operations/capacity` | 관리자이면서 설치·승인한 확장의 현재 식별자·digest가 맞아야 한다. 가입 용량 규칙은 웹 노드당 활동 계정, 워커당 대기 작업과 최고령 작업 시간으로 설정한다. |
| 내 북마크 분류 | `GET /api/bookmarks/folders`, `GET /api/bookmarks/page`, `POST /api/bookmarks/edit` | 본인 계정·현재 글 열람 권한을 확인한다. 저장·분류·해제·되돌리기의 [요청 예시와 한도](bookmark-folders.md)를 참고한다. |
| 작성창 확장 액션 | `GET /api/extensions/attachment-actions` | 로그인 사용자의 작성창에 제공할 활성 액션만 반환한다. `id`는 패키지 식별자, `label`·`icon`은 호스트가 그릴 버튼, `url`·`protocol`은 승인된 외부 편집기다. 목록 조회는 편집기 페이지를 열지 않는다. 열고 난 뒤의 [이미지 형식 협의](../plugins/nyatidraw/README.md)는 `attachment-editor/v1` 메시지로만 이루어지며 이 API나 패키지에 형식 필드를 추가하지 않는다. |
| 초대 링크 관리 | `GET /api/admin/invitations?before`, `POST /api/admin/invitations`, `POST /api/admin/invitations/revoke` | 관리자 전용이다. 발급은 양의 정수 `max_uses`를 받아 `id`와 전체 `url`을 한 번 반환한다. 목록에는 사용 횟수·한도·폐기 상태가 표시된다. 폐기는 `id`를 받는다. |
| 초대 가입 | `POST /api/signup/invitation/check`, `POST /api/signup/invitation` | 확인은 초대 `token`을 받되 사용 횟수를 소비하지 않는다. 가입은 `username`, `password`, 초대 `token`과, 구성된 경우 공개 가입과 같은 형식의 `captcha`를 받는다. 공개 가입 용량 제한과는 별개다. 검증에 실패하면 초대를 소비하지 않고, 성공하면 계정 생성과 횟수 증가가 함께 반영된다. |
| 타임라인·알림 | `GET /api/feed`, `GET /api/notifications`, `GET /api/stream` | 로그인한 계정의 읽기 권한을 적용한다. `kind`는 `home`, `local`, `social`(홈과 로컬의 합집합), `global`(이 서버가 받은 로컬·원격 공개 글)이다. 글로벌은 미팔로우 원격 계정도 포함하되 홈 공개·팔로워·지정 수신자 글과 차단·뮤트·제한된 글을 표시하지 않는다. 피드는 최신 20개를 반환하며 다음 페이지는 `before=next_cursor`, 읽는 범위의 상한은 `ceiling`으로 지정한다. 초기 응답 뒤에는 SSE 변경 신호를 구독한다. 피드·알림의 계정에는 확인된 아바타와 표시 이름 이모지 경로가 포함된다. 목록 조립을 위해 원격 이미지를 다운로드하지 않는다. |
| 알림 목록 | `GET /api/notifications?before&through&viewer_id` | 알림 ID 내림차순으로 최대 20개를 반환한다. 과거 알림은 `before=next_cursor`(미포함)로 이어 읽고, `through`(포함)를 쓰면 지정한 ID보다 오래된 알림은 조회하지 않는다. 페이지가 비어도 `next_cursor`가 있으면 그 위치부터 계속 읽을 수 있다. 선택적으로 `viewer_id`를 넘기면 현재 세션과 일치해야 한다. |
| 답글·인용 알림 | `GET /api/notifications` | `reply_notes`와 `quote_notes`에는 각각 이 페이지에서 읽을 수 있는 답글과 인용 글을 ID별 `Note`로 담는다. 빈 맵은 생략한다. `notes`는 답글 외 알림에 대한 간결한 미리보기다. 삭제되거나 읽을 수 없는 글은 제외한다. 답글·인용 알림은 타임라인 글과 같은 카드로 표시하며 내용 경고와 긴 글 접기도 같다. |
| 읽지 않은 알림 | `GET /api/notifications/unread?viewer_id=…`, `POST /api/notifications/read` | 로그인한 계정의 ID를 넘기면, 현재 볼 수 있는 알림 중 읽지 않은 것이 하나라도 있는지 `true` 또는 `false`로 반환한다. 알림을 열거나 자동으로 불러오는 동작은 읽음 처리하지 않는다. 명시적으로 모두 읽음 처리할 때만 `POST`를 보낸다. `POST`의 선택 필드 `viewer_id`를 넘기면 현재 세션과 일치해야 한다. |
| 리노트 알림 | `GET /api/notifications` | 다른 사용자가 내 글을 순수 리노트하면 원글 작성자에게 `kind: "renote"` 알림이 생긴다. `actor`는 공유자이고 `note_id`는 리노트가 아닌 원글을 연다. 로컬 리노트와 원격 `Announce`에 같은 규칙을 쓴다. |
| 인용 알림 | `GET /api/notifications` | `kind: "quote"`는 승인된 카드 인용을 뜻하며 `note_id`가 인용한 사람의 글을 가리킨다. 일반 링크는 인용 알림을 만들지 않는다. |
| 북마크 | `GET /api/bookmarks`, `POST /api/bookmarks` | 로그인한 계정이 저장한 글을 최신 저장순으로 20개씩 받는다. 다음 페이지는 응답의 `next_cursor`를 `before`로 전달한다. 쓰기는 `note_id`와 원하는 `bookmarked` 값으로 저장·해제하며, 같은 요청을 재시도할 수 있다. 글을 읽을 때의 `bookmarked` 값은 현재 요청자의 저장 상태다. |
| 내 북마크 폴더 | `GET /api/bookmarks/folders?expected_account_id&note_id`, `GET /api/bookmarks/page?expected_account_id&folder_id&before`, `POST /api/bookmarks/edit` | 폴더와 소속은 비공개다. `note_id`를 지정하면 폴더별로 해당 글의 소속 여부를, `folder_id`를 지정하면 해당 폴더의 글만 받는다. 쓰기는 `expected_account_id`와 `edit`을 받는다. [요청 예시·제한·되돌리기](bookmark-folders.md) |
| 글·답글 | `POST /api/notes`, `GET /api/notes/{id}`, `GET /api/notes/{id}/replies` | 작성에는 세션과 재시도 시 재사용할 `request_id`가 필요하다. 조회에는 현재 공개 범위를 적용한다. 글과 답글 목록의 경로에는 22자리 Base62 ID, 기존 UUID, 이관한 Misskey ID를 사용할 수 있다. 이관된 투표는 선택지 순서·집계·복수 선택 여부·마감 시각, 요청자 본인의 과거 선택을 반환한다. 글 응답의 선택 필드 `source_url`에는 원격 글의 웹 원문 주소가 들어간다. 작성자 서버와 일치하는 웹 주소가 없으면 저장된 객체 URI를 사용한다. 로컬 글과 출처를 확인할 수 없는 글은 이 필드를 생략한다. 선택 필드 `html`에는 읽을 수 있는 원격 글의 HTML 원문을 서버가 한 번 파싱한 타입 블록 목록이 들어가고, 화면은 본문을 이 목록으로 그린다. 발신이 `text/html` 원문을 보낸 원격 글만 파싱하며 로컬 글과 HTML이 아닌 원문은 기존 텍스트 렌더링을 그대로 쓴다. 파싱 예산을 넘긴 글도 필드를 생략해 텍스트로 표시한다. 선택 필드 `source_site`에는 사이트 표시 이름 `name`과 캐시된 원격 아이콘의 유무 `has_icon`이 들어간다. |
| 첨부 순서 | `POST /api/notes`의 `input.attachment_ids` | 배열의 첫 번째 ID가 첫 첨부다. 조회 응답의 `attachments`와 ActivityPub Note의 `attachment`도 같은 순서다. 파일 이름·ID·업로드 완료 시각으로 재정렬하지 않는다. |
| 원격 글 이미지 | `GET /remote-media/{id}/preview`, `GET /remote-media/{id}` | 목록은 첨부의 `preview_url`, 뷰어는 `url`을 사용한다. 둘 중 어느 쪽을 먼저 요청해도 같은 원격 사본에서 제공한다. 별도 미리보기가 없는 작은 그림과 기존 캐시는 같은 파일로 응답한다. 앱 프록시에서는 이미지별 `If-None-Match`가 일치하면 304, 공개 S3 모드에서는 해당 객체로 307 응답한다. 오디오·동영상에는 `preview_url`을 제공하지 않는다. |
| 지우고 다시쓰기 | `GET /api/notes/{original_id}/redraft`, `POST /api/notes/redraft`, `POST /api/notes/redraft/delete-original` | 작성자만 원글에서 `input`과 첨부가 든 초안을 받는다. 새 글처럼 `visibility`를 다시 선택할 수 있다. 지정 공개가 아니면 `recipient_handles`는 비운다. 전송은 `original_id`, 초안의 `request_id`를 유지한 `input`, `original_deleted: false`로 새 글과 기존 글 삭제를 한꺼번에 처리한다. 먼저 지울 때만 `delete-original`에 `original_id`·`request_id`를 보내고 이후 전송에서 `original_deleted: true`를 쓴다. |
| 원격 사이트 아이콘·사진 캐시 | `GET /site-icons/{host}`, `GET /site-icons/{host}/cached`, `GET /profile-media/{account}/avatar/cached` | 사이트 아이콘과 캐시 전용 아바타 미리보기는 화면을 열 때 외부에 요청하지 않는다. 유효한 사본이 없으면 404다. `has_icon`은 원격 URL만으로 참이 되지 않는다. 워커가 사이트에서 안내한 CDN 아이콘도 출처·네트워크·이미지 검사를 거쳐 캐시한다. |
| 다이렉트 | `POST /api/notes` | `input.visibility: "specified"`는 글을 지정 수신자에게만 보낸다. 비어 있지 않은 `input.recipient_handles`를 보내면 그 목록을 사용하고, 그렇지 않으면 본문의 MFM 계정 멘션을 사용한다. 코드·plain·링크 라벨은 멘션으로 세지 않는다. 수신자는 최대 32명이며 작성자 자신을 포함할 수 있다. 독립 글에 수신자와 본문 멘션이 모두 없으면 작성자만 읽을 수 있는 글을 저장하며 다른 계정에 알림 또는 연합 배달을 하지 않는다. 작성자만 명시한 글도 다른 계정에 보이지 않는다. 다이렉트 원글에 다이렉트로 답할 때는 원래 참여자 중에서만 고른다. 빈 목록으로 원래 참여자 전원에게 보내지 않는다. |
| 게시 계정 확인 | 위 글 작성·다시쓰기·먼저 삭제 및 `POST /api/media/upload` | 작성창은 전송을 시작한 계정의 `expected_account_id`를 함께 보낸다. 글 API에서는 JSON, 업로드에서는 쿼리 인자다. 다른 탭에서 로그인 계정이 바뀌면 서버는 `412`로 거절한다. 이전 클라이언트는 생략할 수 있다. |
| 내 글의 전송 확인 | 글 응답의 `Note.own_publish_receipt` | 서버가 내 글에 기록한 `request_id`다. 작성자 본인에게만 값이 있을 때 반환하며, 비로그인·다른 계정의 응답과 연합 문서에는 넣지 않는다. 클라이언트는 작성자와 영수증을 함께 확인해 전송 중인 글을 실제 글로 교체한다. |
| 답글 범위와 수신자 | `POST /api/notes`의 `input.reply_to`, `input.visibility`, `input.reply_recipient_handles` | `reply_to`에는 읽을 수 있는 원글의 내부 ID를 지정한다. 내 답글의 공개 범위는 원글과 별도로 정한다. 팔로워 원글에 팔로워 범위로 답할 때는 기존 팔로워 집합을 유지한다. `reply_recipient_handles`는 답글에만 허용하는 최대 32명의 목록이며 비어 있지 않은 `recipient_handles`와 함께 쓸 수 없다. 비지정 답글에서 생략하면 보통 원글 작성자에게 답글 알림을 보내지만, 비공개 원글과 범위가 달라지면 자동으로 보내지 않는다. `[]`는 자동 수신자를 끄고 본문 멘션은 그대로 둔다. 지정 공개에서 수동 목록은 비워 둘 수 없다. 구 서버와 호환할 때는 지정 공개 답글에 비어 있지 않은 `recipient_handles`만 보낸다. 원글을 볼 수 없는 조회자에게는 답글의 부모 ID·작성자·첨부도 노출하지 않는다. |
| 답글 초안의 멘션 | `Note.body_mention_handles` | 원글 본문에서 읽은 MFM 또는 HTML 멘션 핸들이다. 비어 있으면 생략한다. 코드·일반 링크 라벨과 단순 ActivityPub 배달 주소는 포함하지 않는다. 답글 초안에 넣을 후보이며, 저장한 수동 답글 대상이나 지정 공개 열람 권한과는 별개다. |
| 답글 원문 미리보기 | `Note.reply_parent` | 피드·답글 알림에서 읽을 수 있는 바로 위 원문의 `id`·`public_id`, 작성자 이름·핸들·아바타, 작성 시각·공개 범위와 `body`를 쓴다. `body`는 `text` 또는 `warning` 중 하나이며 경고가 있으면 본문 발췌를 싣지 않는다. 선택 필드 `name_emojis`·`excerpt_emojis`는 각각 표시 이름과 발췌에 쓰인 커스텀 이모지다. |
| 대화 상세 | `GET /api/notes/{id}` | `ancestors`는 저장된 글에서 바로 위 원문부터 거슬러 최대 20개를 찾아 오래된 순서로 담는다. 읽을 수 없거나 삭제된 원문, 뮤트한 작성자에서 끊는다. 이 요청은 원격 조회를 일으키지 않는다. 간접 수신한 답글의 공개 원문이 백그라운드에서 연결되면 다음 조회에 반영된다. `earlier_context_unavailable`은 이전 문맥을 표시할 수 없다는 뜻으로, 누락된 글의 내용이나 원인을 밝히지는 않는다. `note`는 선택한 글이고 `replies`는 그 글의 답글 페이지다. 세 부분 모두 전체 글 카드로 표시한다. 기본값은 바로 아래 답글만 조회한다. 상세 조회와 답글 페이지 조회 모두 `expanded=true`를 붙이면 읽을 수 있는 후속 답글까지 깊이 우선 순서로 최대 20개씩 반환한다. 같은 부모의 답글은 ID 내림차순으로 표시한다. 읽기 권한이 없거나 삭제·뮤트된 글의 하위 분기는 탐색하지 않는다. `before`는 이 조회 방식으로 반환한 `next_cursor`이며, 읽을 수 있는 연결이 끊긴 커서는 빈 페이지를 반환한다. 깊이는 선택한 글 아래 최대 128개로 제한하고 웹에서는 더 깊은 답글을 해당 글에서 이어 읽을 수 있다. |
| 인용 | `POST /api/notes` | `input.quote_id`는 읽을 수 있는 공개·홈 원문의 내부 ID다. 인용 글도 공개·홈의 독립 글이어야 한다. `input.allow_quotes`는 새 글의 인용 허용 여부이며 공개·홈 글에서 생략하면 계정의 마지막 선택을 사용한다. 팔로워·지정 공개 글은 인용을 허용하지 않는다. 카드 표시 권한을 확인할 수 없는 원문은 링크로 게시한다. 홈 글을 공개 피드로 승격하지 않는다. |
| 인용 원문 작성자 | `Note.renote` | `author`는 표시 이름이다. 이름에 쓰인 커스텀 이모지는 선택 필드 `author_name_emojis`에 담고, 없으면 생략한다. |
| 인용 작성 기본값·안내 | `GET /api/settings/quote-composer`, `POST /api/settings/quote-composer/dismiss-notice` | 로그인한 계정의 조회 결과는 `{allow_quotes, notice_dismissed}`다. `allow_quotes`는 처음에 `true`이며 성공적으로 게시한 마지막 공개·홈 글의 선택이다. 작성 중 변경, 실패, 중복 요청, 비공개 글과 기존 글 수정은 이를 바꾸지 않는다. 안내 닫기는 같은 origin의 인증 요청으로 `notice_dismissed`만 저장하며 기본값과 독립적이다. |
| 투표 | `POST /api/notes`, `POST /api/polls/vote` | 작성할 때 `poll.choices` 2~10개와 `multiple`을 보낸다. 마감은 `expires_in_seconds`(게시 후 초) 또는 `expires_at`(시차 포함 RFC 3339) 중 하나만 지정한다. 1초~3,650일 이내이며 둘 다 생략하면 마감이 없다. 웹 작성창은 기본 604800초를 보낸다. 기표는 `note_id`와 0부터 시작하는 `choice`를 받고 현재 집계를 반환한다. |
| 검색 | `GET /api/search?q=…&kind=accounts`, `kind=notes` | 로그인한 세션에서 2~100자·최대 8개 단어를 검색한다. 글 탭은 로컬 글 주소, 정확한 원격 HTTP(S) 객체 주소와 해당 객체가 안내한 같은 출처의 웹 주소(최대 2,048바이트)를 인식한다. 저장된 글 중 열람·검색 조건을 통과한 글만 반환한다. 원격 요청이나 과거 글 가져오기는 하지 않는다. 결과는 최대 20개이며 `before`에 `next_cursor`를 넘겨 이어 읽는다. |
| 리노트·다시 리노트·취소 | `POST /api/renotes`, `POST /api/notes/delete` | 공개·홈 일반 글의 `note_id`, `visibility`(`public`/`home`), 재시도용 `request_id`를 보낸다. 기본 요청은 이미 활성인 내 리노트를 중복 생성하지 않는다. **다시 리노트**하려면 현재 내 리노트 ID를 `replace_id`로 보낸다. 한 트랜잭션에서 이전 공유를 취소하고 새 ID로 공유하며, 오래된 `replace_id`는 `409`다. 홈 원글이나 홈 공유를 공개로 넓히지 않으며 팔로워·지정 수신자 원글은 공유할 수 없다. 반환한 내 리노트 ID를 삭제하면 취소된다. 피드의 `id`와 `author`는 리노트 활동에 속한다. 순수 리노트의 원글은 `renote_target`으로 한 단계만 제공하며 답글·리액션·북마크에는 `renote_target.id`를 쓴다. 인용 요약은 `renote`에 들어간다. |
| 글 수정·이력 | `POST /api/notes/{id}/edit`, `GET /api/notes/{id}/history?before=…` | 본인 글의 `body`, `cw`, 이력에서 읽은 `expected_revision`과 선택적인 `allow_quotes`를 전송한다. 인용 허용 변경은 공개·홈 글에만 적용하며 다른 새 글의 기본값을 바꾸지 않는다. 최초판은 0이며 경합하면 `409`다. `items`는 최신순으로 최대 20판이다. 더 오래된 판이 있으면 `next_before`와 마지막 항목의 비교 대상 `older_neighbor`를 함께 반환한다. 현재 글을 볼 수 있는 사람만 이전 본문과 CW를 볼 수 있다. 삭제하면 이력도 지운다. |
| 커스텀 이모지 찾기 | `GET /api/emojis?q=…&after=…`, `GET /api/emojis/matches?names=…` | 카탈로그는 공개 이름과 이관한 별칭을 부분 검색한다. 응답의 `categories`는 해당 페이지에서 그룹이 지정된 이름과 그룹명의 대응표다. 각 페이지에 이름을 최대 32개 반환하며 다음 요청의 `after`에 `next_cursor`를 넣는다. `matches`는 쉼표로 구분한 정확한 이름 중 공개된 이름만 반환한다. |
| 리액션 | `POST /api/reactions` | `note_id`와 `emoji`(Unicode 또는 로컬 `:이름:`)를 받는다. 계정당 글 하나에 하나를 설정하며 `emoji: null`로 취소한다. |
| 리액션 참여자 | `GET /api/notes/{note_id}/reaction-participants?emoji=…&before=…` | 글 응답의 내부 `id`와 리액션의 정확한 `emoji` 값을 쓴다. 각 페이지에서 글 열람 권한을 확인한 뒤 현재 참여자 `items`와 `next_cursor`를 반환한다. 다음 요청에는 그 커서를 `before`에 넣는다. 이름이 같아도 원격 호스트가 다르면 다른 리액션이다. |
| 이모지 등록·교체 | `POST /api/admin/emojis/{name}` | 같은 origin에서 로그인한 관리자가 Dioxus FileStream으로 이미지 하나를 보낸다. 원본 형식·크기·프레임을 보존한다. 선택적 쿼리는 `category`, `aliases`, `license`, `sensitive`, `local_only`, `allowed_roles`다. 별칭과 역할 ID는 쉼표로 구분한다. 그룹을 생략하거나 비워서 이미지를 교체하면 기존 그룹을 유지한다. |
| 이모지 관리 목록 | `GET /api/admin/emojis?after=…&q=…` | 관리자 전용. 이름·별칭·분류로 검색하며 이름순 50개씩 조회한다. |
| 원격 이모지 정보·가져오기 | `POST /api/admin/emojis/remote-detail`, `POST /api/admin/emojis/import` | 같은 origin의 관리자 전용. `remote-detail`은 HTTPS 서버 `origin`과 `name`으로 Misskey의 [`GET /api/emoji`](https://github.com/misskey-dev/misskey/blob/5163caea120c901017eb52da17332939d527b8f2/packages/backend/src/server/api/endpoints/emoji.ts)를 인증 없이 조회한다. 아직 저장하지 않는다. `import`는 확인한 `EmojiImport`의 이미지·분류·별칭·라이선스·민감 여부·로컬 한정·원본 역할 ID를 저장한다. 원본 서버의 역할 ID는 로컬 권한이 아니다. 같은 이름의 로컬 이모지가 이미 있으면 덮어쓰지 않고 409로 거절한다. |
| 서버가 아는 원격 이모지 | `GET /api/admin/emojis/known-remote?q=…&before=…`, `GET /api/admin/emojis/known-remote/detail?host=…&name=…`, `POST /api/admin/emojis/known-remote/import` | 관리자 전용. 정규 `(host, name)`별 목록을 40개씩 반환한다. 검색 순서는 코드 정확 일치 → 코드 접두 → 코드 부분 일치 → 별칭 → 호스트이며 동점과 검색 없는 목록은 `page_key`순이다. 다음 페이지는 같은 `q`와 응답의 `next_cursor`를 `before`로 보낸다. 목록은 DB만 읽고 `preview_url`은 같은 origin 경로이거나 없음이다. `detail`은 저장된 원본 주소와 편집 가능한 분류·별칭·라이선스·민감·로컬 한정·역할 ID를 반환한다. `import`는 고정된 `(host, name)`의 저장된 원본 이미지를 받아 `EmojiImport.name`을 목적지 코드로 쓴다. 로컬 이모지와 충돌하면 409다. 원본 글·계정이 삭제되거나 정지되면 보존 행을 철회하며, 원본 글의 비공개 여부는 공개 이모지의 목록 등재와 무관하다. |
| 원격 이모지 이용 조건 | 위 `known-remote/detail`·`import` | 상세는 `(host, name, 원본 이미지 URL)`에 맞는 AP `_misskey_license.freeText`를 확인한다. 보관한 정보에 없으면 원격 서버의 같은 origin `/api/emoji`에서 코드와 이미지가 모두 일치하는 이용 조건만 쓴다. 가져오기 전 편집할 수 있고, 명시적인 빈 문자열은 이용 조건을 지운다. |
| 원격 이모지 미리보기 | `GET /known-remote-emoji-icons/{host}/{name}` | 저장된 원본 주소의 사본을 제공한다. 목록·상세 조회와 가져오기는 관리자 전용이다. |
| 이모지 메타데이터 조회·편집 | `GET`, `POST /api/admin/emojis/{name}/metadata` | 관리자가 이름으로 정확히 한 항목을 조회한다. 같은 origin의 POST는 이미지를 다시 올리지 않고 메타데이터를 교체한다. |
| 원격 글의 본문 이모지 | `GET /remote-note-emoji-icons/{note_id}/{name}` | 발신자의 Emoji 태그가 MFM 또는 HTML 본문의 이모지와 일치해야 한다. HTML 코드와 일반 이미지 설명은 텍스트로 남긴다. 글 공개 범위와 관계없이 같은 방식으로 이미지를 제공한다. |
| 관계 | `POST /api/follow`, `GET /api/relationships/{user_id}`, `POST /api/relationships` | 로그인한 계정이 팔로우·차단·뮤트를 바꾼다. 승인 대기는 `follow_pending`으로 반환한다. 대기 중 `following: false`를 전송하면 요청을 취소한다. |
| 프로필 고정글 | `POST /api/profile/pins` | 소유자가 `{note_id,pinned}`로 공개·홈 글을 고정하거나 내린다. 최대 다섯 개이며 프로필 첫 페이지의 `pinned_notes`로 읽는다. ActivityPub actor의 `featured` 컬렉션에서는 원래 글 ID를 읽는다. |
| 팔로우 승인 | `POST /api/settings/follow-approval`, `GET /api/follow-requests?before=…`, `POST /api/follow-requests/respond` | 설정은 `locked`를 받는다. 선택 항목인 `expected_account_id`가 현재 로그인한 계정과 다르면 `412`로 거절한다. 받은 요청은 커서로 이어 읽으며, 당사자가 `request_id`와 `approve`로 응답한다. |
| 팔로우 환영 문구 | `POST /api/settings/profile/edit`의 `changes`; `GET /api/notifications` | `https://misskey-hub.net/ns#_misskey_followedMessage`에 1~256자의 공개 문자열을 저장하거나 `null`로 지운다. 팔로우 성립 시 로컬 팔로워의 알림은 `kind: "follow_welcome"`와 `welcome`을 담는다. 신청 중이나 거절 시에는 보내지 않는다. Misskey `Person` 문서에서는 `_misskey_followedMessage`로 읽고 쓴다. |
| 내 설정 조회 | `GET /api/settings/preferences`, `GET /api/settings` | 로그인한 본인의 설정을 조회한다. `/api/settings/preferences`는 전체 조회 응답과 같은 필드를 반환하되 저장공간 사용량(`media_used_bytes`)과 한도(`media_quota_bytes`)는 제외한다. |
| 프로필·화면 설정 | `POST /api/settings/profile`, `POST /api/settings/display` | 로컬 프로필은 `display_name`·`bio`와 선택적 `is_cat`을 저장한다. 이전 클라이언트가 `is_cat`을 생략하면 그대로 유지한다. 화면 모드는 `single` 또는 `deck`. 화면 저장에 `expected_account_id`를 보내면 현재 로그인한 계정과 다를 때 `412`로 거절한다. 기존 일괄 저장 경로 `POST /api/settings`도 지원한다. |
| 모바일 타임라인 바로가기 | `GET /api/settings/preferences`, `POST /api/settings/mobile-primary-feed` | `mobile_primary_feed`는 모바일 하단의 메뉴 바로 오른쪽 버튼으로 열 타임라인이다. 기본값은 `home`이며, `{"feed":"global"}`처럼 `home`, `local`, `social`, `global` 중 하나를 저장한다. 가운데 칼럼 버튼에서는 나머지 타임라인과 위젯을 고른다. 설정은 현재 로그인한 계정에만 적용되며 PC의 `display_mode`나 덱 배치는 바뀌지 않는다. |
| 확장 프로필 설정 | `GET /api/settings/profile/editor`, `POST /api/settings/profile/edit` | 로그인한 사용자 본인의 계정과 편집 가능한 필드(`iri`, `kind`, `label`)를 받는다. 저장할 때 `display_name`, `bio`, 조회한 `revision`(`account.extension_revision`), 바뀐 `changes: [{iri,value}]`만 보낸다. `null`은 해당 속성 삭제이고 `false`는 값이다. 오래된 판이나 같은 속성에 대한 상충 제안은 `409`이며 일부만 저장하거나 발송하지 않는다. |
| 프로필 추가 정보 | `GET /api/settings/profile/editor`, `POST /api/settings/profile/fields` | 조회의 `profile_fields`는 `{revision,fields:[{name,value}]}`. 저장은 `account_id`, `revision`, 순서 있는 `fields`를 받는다. 최대 네 줄·이름과 값 각 255자, 빈 목록으로 삭제한다. 계정·판 불일치는 `409`. 공개 프로필의 값은 안전한 텍스트와 선택적 링크 조각으로 반환하며 링크 인증을 뜻하지 않는다. |
| 계정 모양 | `GET /api/settings/preferences`, `POST /api/settings/appearance` | `appearance.theme`은 `light` 또는 `dark`, `font_size`는 `very_small`, `small`, `normal`, `large`, `very_large`다. `accent_color`는 `#RRGGBB`이며 `null`은 기본 강조색이다. `fields`가 `theme`이면 테마·강조색만, `font_size`면 글자 크기만 저장한다. 생략하거나 `null`이면 기존처럼 모두 저장한다. `expected_account_id`를 보냈는데 현재 로그인한 계정과 다르면 `412`다. 응답에는 저장 후 전체 모양 설정이 들어 있다. |
| 반복 안내 닫기 | `POST /api/settings/dismiss-notice` | 같은 origin에서 `{"expected_account":"내 계정 ID","notice":"edit"}`처럼 한 항목을 닫는다. 계정이 다르면 `409`. 응답과 `GET /api/settings`의 `dismissed_notices`는 닫은 항목을 합친 비트맵이다. `edit` 1, `direct` 2, `reply_scope` 4, `bookmark_folders` 8, `search_scope` 16, `welcome` 32, `profile_fields` 64. 같은 항목을 다시 닫아도 다른 선택은 유지된다. 인용 허용 안내는 기존 인용 설정을 사용한다. |
| 덱 배치 | `GET /api/settings/deck?expected_account=…`, `POST /api/settings/deck` | 로그인 계정 ID와 `expected_account`가 같아야 한다. 조회 응답은 `{revision, layout: {stacks: [[cell, …], …]}}`. 미설정이면 판 `0`과 기본 배치다. 저장할 때 `expected_account`, `expected_revision`, `layout`을 보낸다. 계정이나 판이 다르면 `409`, 유효하지 않은 배치는 `400`이며 일부만 저장하지 않는다. 일반 회원이 관리자용 위젯을 새로 추가하거나 같은 키의 수를 늘리면 `403`이다. 남아 있던 관리자용 위젯을 이동·삭제하거나, 다른 비활성 위젯을 그대로 저장할 수 있다. 빈 덱은 `stacks: []`다. |
| 덱 칼럼 | 위 `layout`의 각 `cell` | 고유 `id`, `kind`, `width`(자동 `null`, 남은 공간 `"fill"`, 고정 180~1600px), `height`(`"fill"`, `"fit"`, `{"pixels":80}`처럼 80~2000px). 총 32개 칼럼까지 저장한다. `kind`는 `"empty"`, `"home"`, `"local"`, `"social"`, `"global"`, `"notifications"` 또는 `{"widgets":{"name":"위젯","widgets":["io.github.nyabia.deck-clock/local-clock"]}}`다. 컨테이너의 `widgets`는 순서 있는 목록이며 서로 다른 키를 0~8개 담는다. `name`은 자동 이름을 뜻하는 `null` 또는 덱 안에서 겹치지 않는 1~64자 이름이다. 구형 `{"widget":"패키지/위젯"}`은 위젯 하나를 담은 칼럼으로 읽는다. |
| 덱 위젯 목록 | `GET /api/extensions/deck-widgets` | 로그인한 계정에 승인·활성 상태인 패키지의 위젯을 반환한다. [기본팩](../plugins/deck-clock/README.md)은 로그인한 회원에게, [관리자 위젯팩](../plugins/server-status/README.md)은 관리자에게만 반환한다. 패키지를 꺼도 저장된 덱에서 해당 키를 삭제하지 않는다. |
| 덱 서버 상태 | `GET /api/extensions/server-status?digest=…` | 관리자만 활성·승인된 관리자 위젯팩의 현재 `digest`로 조회한다(권한 없음 `401`/`403`, 팩 또는 digest 불일치 `404`). `sampled_at`과 `active_users`, `web`, `workers`, `queue_depth`, `queue_age`(초)를 반환하며, 30초 이내 측정이 없으면 `null`이다. 별도 집계를 만들지 않는다. |
| 인용 카드 | 피드·글 응답의 `renote` | 바로 인용한 원문의 `html`은 허용된 링크와 문단 등으로 구성한 발췌 노드다. 이 값이 없으면 `excerpt`를 사용한다. `has_nested_quote`가 참이면 원문에도 인용이 있지만 그다음 글의 본문이나 ID는 싣지 않는다. 내용 경고의 본문은 발췌하지 않는다. |
| 프로필 읽기 | `GET /api/users/{username}?before=…` | 계정, 권한에 맞는 글, 활성 표시 확장으로 결정한 `avatar_ears`를 반환한다. 로컬은 짧은 이름 또는 이 서버의 도메인(포트 포함)을 붙인 핸들로 읽는다. 원격은 저장된 철자를 우선하고, 일치하지 않으면 대소문자를 무시해 유일하게 식별되는 계정만 반환한다. 미발견·모호한 이름·열람 불가 계정은 404이며, GET 자체는 원격 계정을 가져오지 않는다. |
| 프로필 통계 | `GET /api/users/{username}` | 첫 페이지의 `stats`에 열람 가능한 글 수 `posts`, 성립한 관계 수 `following`·`followers`를 담는다. 팔로워 목록을 비공개로 둔 계정은 본인 외에는 `followers`를 생략한다. 원격 계정도 이 서버에 저장된 범위에서만 집계한다. |
| 프로필 소개 | `ProfileView.user.bio`, `ProfileView.bio_html` | 원격 계정의 `bio`는 일반 텍스트다. 선택 필드 `bio_html`은 원격 소개의 서식을 글 본문과 같은 타입 블록으로 담는다. 원본 HTML이나 외부 링크·이미지는 전달하지 않는다. 필드가 없으면 원격은 `bio`를 일반 텍스트로, 로컬은 MFM으로 표시한다. |
| 멘션으로 프로필 열기 | `POST /api/users/open-mention` | 로그인한 사용자가 본문에서 선택한 `username` 핸들을 보낸다. 저장된 계정이면 외부 요청 없이, 처음 보는 원격 계정이면 WebFinger와 서명된 Actor 조회 후 정규 핸들을 문자열로 반환한다. WebFinger에서 계정을 찾을 수 없다고 응답하면 원격 조회 실패임을 알린다. 단순 페이지 조회로는 실행되지 않는다. |
| 원격 계정 | `POST /api/relationships/resolve` | 연합이 활성화됐을 때 로그인한 사용자가 `@사용자@서버` 또는 원격 actor URL로 조회한다. 최근 24시간 안에 검증한 프로필은 재사용하며 핸들은 주소 연결까지 검증돼야 한다. 같은 노드의 동시 조회는 같은 대상을 한 번만 가져온다. 요청자별 차단·정지·연합 정책은 매번 적용한다. 일반 프로필 조회용 캐시를 수신 서명 검증에 쓰지 않는다. |
| 연합 서버 신원 | `GET /ap/instance`, `GET /ap/instance/outbox` | 연합을 켠 서버는 원격 조회에 서명하는 `Application`과 같은 출처의 빈 `OrderedCollection`을 공개한다. 이 outbox는 사용자의 글이나 서버에서 배달한 활동 목록이 아니다. |
| NodeInfo | `GET /.well-known/nodeinfo`, `GET /nodeinfo/2.0`, `GET /nodeinfo/2.1` | 연합을 켜면 두 버전의 문서 주소를 공개한다. 2.1의 `software.repository`는 소스 저장소 URL이다. 운영자가 바꾸는 인스턴스의 소프트웨어 링크와 별개이며, 2.0에서는 이 필드를 보내지 않는다. |
| 상대 서버별 송수신 기록 | `GET /api/admin/monitoring/peers?q&after&filter&sort` | 관리자 전용이다. `q`는 서버 이름 접두사, `after`는 직전 응답의 `next_after`를 그대로 사용한다. `filter`는 `all`·`problems`·`successful`·`unobserved`, `sort`는 `problems`·`recent`·`address`다. 최대 30개의 `items`에 `authority`, 방향별 `outbound`·`inbound` 및 `next_outbound_retry_at`을 반환한다. `null`은 관측 없음이지 성공 0건이나 다운 판정이 아니다. 다음 가능 시각은 실제 배달을 보장하지 않는다. 응답은 `private, no-store`다. |
| 첨부 화질 | `POST /api/media/upload`의 `high_quality` | 그림마다 기본 `false`. 표준은 긴 변 `MEDIA_MAX_DIMENSION`, 고화질은 긴 변 `NOTE_ATTACHMENT_HQ_MAX_EDGE`·3,200만 px·`NOTE_ATTACHMENT_HQ_MAX_BYTES` 이내 뷰어다. 두 경우 모두 EXIF 방향을 적용하고 원본 메타데이터를 버리며 확대하지 않는다. 타임라인 미리보기는 모드와 무관하게 `NOTE_ATTACHMENT_PREVIEW_EDGE`·`NOTE_ATTACHMENT_PREVIEW_MAX_BYTES` 이내다. 동영상·오디오·원격 미디어·이모지 정책은 그대로다. |
| 글 첨부 거부 | `POST /api/media/upload` | `413`은 한 파일이 처리 한도를 넘은 경우(`file_too_large`)와 계정 저장 공간 부족(`quota_full`)을 구분한다. 지원하지 않는 형식은 `unsupported_media`다. 클라이언트는 Dioxus 오류의 `ServerError.details`에 있는 알려진 값만 표시하며, 사유가 없는 413을 계정 용량 부족으로 단정하지 않는다. |
| 로컬 글 첨부 | `POST /api/media/upload`, `GET /media/{id}`, `GET /media/{id}/preview` | 업로드에는 세션이 필요하다. `url`은 뷰어, 선택적 `preview_url`은 따로 저장한 미리보기다. 게시 전에도 주소로 파일을 읽을 수 있다. 새 글의 `attachment_alts`, `sensitive_attachment_ids`로 대체 텍스트와 민감 표시를 지정한다. |
| 애니메이션 이미지 | `POST /api/media/upload`, `GET /remote-media/{id}`, `GET /remote-note-emoji-icons/{id}/{name}` | 새 글 첨부와 원격 이미지 사본은 APNG·GIF·애니메이션 WebP를 `image/webp`로 제공한다. 재생 시각은 밀리초 단위로 반올림한다. 글 첨부의 미리보기가 크기 한도를 맞추지 못하면 첫 프레임을 쓴다. |
| 첨부 다운로드 | `Attachment.download_url`, `GET /media/{id}/download`, `GET /remote-media/{id}/download` | 프록시에서는 `Content-Disposition: attachment`로 전달한다. 직접 제공에서는 객체 URL을 사용하며 응답 헤더는 저장소나 CDN이 정한다. 업로드 당시 파일 이름은 보관하지 않는다. |
| 첨부 크기 | `Attachment.size_bytes` | `url`로 받는 뷰어 파일의 바이트 수다. 계정 저장 용량은 여기에 별도로 저장한 미리보기의 바이트 수도 더한다. 크기를 모르는 원격 첨부에는 값이 없을 수 있다. |
| 민감 첨부의 색 미리보기 | `Attachment.blurhash` | 선택적 BlurHash 문자열이다. `sensitive`가 참이면 사용자가 열기 전까지 `url`·`preview_url`을 요청하지 않고 이 값으로만 그린다. 해시가 없거나 유효하지 않으면 중립색을 쓴다. |
| 수신한 원격 첨부 | `GET /remote-media/{id}` | 원본은 그림 64 MiB, 동영상·오디오 128 MiB까지 받는다. 파일 크기를 넘으면 `413`이다. 그림은 한 변 16,384px, 정지 화면·애니메이션 한 프레임 3,200만 화소, 애니메이션 전체 6,400만 화소·600프레임 이내에서 디코더 메모리 제한을 적용한다. 그림은 재인코딩하고 동영상·오디오는 형식을 검증한다. 팔로워 한정·지정 공개 첨부도 같은 캐시를 사용한다. |
| 기존 연합 첨부 주소 | `GET /ap/media/{id}` | `/media/{id}`와 같은 응답이다. 예전 `recipient`와 `proof`는 읽지 않는다. |
| 프로필 사진·배너 | `POST /api/settings/profile-media`, `GET /avatar/@사용자`, `GET /media/{id}/avatar` | 로그인한 사용자가 자신의 업로드 ID를 `slot`(avatar 또는 banner)과 `media_id`로 지정한다. null로 제거한다. 아바타는 로컬 전체 핸들로도 조회할 수 있다. 기본 아바타 계정은 `/identicon/계정@호스트`에서 PNG를 제공한다. `Account.avatar_url`은 뷰어용 경로이며 `/media/{id}/avatar`는 현재 로컬 프로필에 지정된 파일의 긴 변 256px, 128KiB 이내 미리보기를 제공한다. 크기 한도에 들어가는 기존 파일을 재사용하고 필요하면 WebP 파생 파일을 생성해 만료되는 저장소 캐시에 보관한다. |
| 새 글의 기본 공개 범위 | `GET /api/settings/preferences`, `POST /api/settings/default-visibility` | 로그인한 로컬 계정의 개인 설정이다. `default_visibility`는 `public`, `home`, `followers`, `specified` 중 하나이며 `null`로 보내면 마지막 사용 모드로 되돌린다. 읽을 때 필드가 없어도 마지막 사용으로 해석한다. `expected_account_id`를 보냈는데 현재 로그인한 계정과 다르면 `412`다. 저장 응답은 `GET /api/settings`와 같은 전체 설정이다. 이 값은 새 작성창의 기본 선택이지 다른 클라이언트가 보내는 글의 공개 범위를 덮어쓰는 서버 정책이 아니다. |
| 원격 프로필 사진·배너 | `GET /profile-media/{계정ID}/{slot}`, `GET /profile-media/{계정ID}/avatar/preview` | `slot`은 `avatar` 또는 `banner`다. 원격 프로필 이미지·커스텀 이모지·서버 아이콘은 최대 16 MiB까지 받는다. 아바타 뷰어와 긴 변 256px, 128KiB 이내 미리보기는 한 번의 검증된 원격 조회에서 생성하고 같은 캐시 수명을 쓴다. `avatar/cached`는 유효한 미리보기 사본만 제공한다. 계정 응답의 아바타 경로에 있는 `v`는 원격 출처 변경 시 브라우저를 갱신하기 위한 불투명한 버전이며, 응답은 항상 현재 프로필 출처를 확인한다. 로컬·원격 미리보기는 이미지별 `If-None-Match` 검증과 공개 S3 리다이렉트를 지원한다. |
| 표시 이름 이모지 | `Account.name_emojis`, `GET /remote-name-emoji-icons/{계정ID}/{이름}` | 등록된 로컬 이모지나 계정 문서의 Emoji 태그에 일치하는 `:이름:`만 `{name,url}`로 제공한다. 원격 이름에는 계정별 로컬 경로를 쓰며 프로필·피드·검색·알림에서 같은 컴포넌트로 표시한다. 짝이 없으면 원래 텍스트를 유지한다. |
| 이모지 외부 주소 | `GET /emoji-icons/{name}`, `GET /emojis/{name}`, `GET /emoji/{name}.webp` | `/emoji-icons/`는 실제 형식의 원본 이미지를 제공한다. 연합을 활성화하면 공개 로컬 이모지의 ActivityPub 객체도 제공한다. 기존 웹 이미지 경로는 `{name}.webp`·`{name}@..webp`·`{name}@.webp`를 받는다. `?static`과 `?badge`는 이미지 형태를 고르며 전달 모드를 고르지 않는다. |
| 첨부 한도 | `POST /api/admin/site`, `POST /api/settings/media-quota` | 관리자만 서버 기본값과 로컬 계정별 한도를 설정한다. 관리 화면의 단위 선택은 바이트로 환산한다. 서버 기본값 `null`은 무제한이고 사용자별 값은 상속·무제한·지정 바이트를 구분한다. |

개발 서버에서 비로그인 조회를 실행할 수 있다.

```sh
curl -fsS http://localhost:8080/api/site
curl -fsS http://localhost:8080/api/public-preview
```

공개 이모지를 이름이나 별칭으로 검색한다. 다음 예는 이름에 `parrot`이 들어가거나 공개 별칭에 같은 문자열이 있는 항목을 찾는다.

```sh
curl -fsS -G "$BASE_URL/api/emojis" --data-urlencode 'q=parrot'
```

로그인한 작성창에서 `@reader@`까지 입력했을 때의 계정 후보는 다음 요청으로 확인한다. 응답에는 이 서버가 이미 알고 있는 계정이 최대 8개 들어 있다. `COOKIE_JAR`는 로그인 세션을 보관한 쿠키 파일이다.

```sh
curl -fsS -b "$COOKIE_JAR" -G "$BASE_URL/api/mentions/suggestions" \
  --data-urlencode 'query=reader@'
```

빈 개발 DB에서 공개 피드 응답은 `{"items":[],"next_cursor":null}`이다.

로그인한 로컬 검증 계정으로 글을 검색하는 예다. `BASE_URL`은 해당 인스턴스 주소, `COOKIE_JAR`는 로그인 응답에서 보관한 쿠키 파일이다. 결과의 `next_cursor`가 있으면 다음 요청에 `before`로 전달한다.

```sh
curl -fsS -b "$COOKIE_JAR" -G "$BASE_URL/api/search" \
  --data-urlencode 'q=퇴근' --data-urlencode 'kind=notes'
```

글 상세는 첫 요청에서 원글과 답글 첫 페이지를 받는다. 로그인한 뷰어가 답글을 게시하거나, 화면에 열린 대화의 답글 수가 SSE로 바뀌면 같은 세션으로 대화를 다시 조회한다. `NOTE_ID`는 원글의 내부 ID다.

```sh
curl -fsS -b "$COOKIE_JAR" "$BASE_URL/api/notes/$NOTE_ID?expanded=true"
curl -fsS -b "$COOKIE_JAR" "$BASE_URL/api/notes/$NOTE_ID/replies?expanded=true"
# 다음 페이지는 이전 응답의 next_cursor를 그대로 넘긴다.
curl -fsS -b "$COOKIE_JAR" -G "$BASE_URL/api/notes/$NOTE_ID/replies" \
  --data-urlencode 'expanded=true' --data-urlencode "before=$CURSOR"
```

팔로워 원글에 팔로워 범위로 답한 경우에는 원글의 공개 대상 계정과 그 팔로워만 알림 대상으로 지정할 수 있다. 연합을 켠 서버에서 원격 팔로워 범위를 확인할 수 없으면 그 범위로는 게시하지 않는다. 공개·홈으로 변경한 답글을 연합으로 보낼 때는 비공개 원글의 `inReplyTo` 주소를 첨부하지 않는다.

비지정 답글의 명시 대상은 본문 멘션과 별개로 저장하며, 글 수정 뒤에도 유지한다. 원글 작성자가 대상이면 답글 알림을, 다른 명시 대상과 읽을 수 있는 본문 멘션에는 멘션 알림을 보낸다. 같은 계정에 알림을 중복 생성하지 않는다. 작성자를 명시 대상에서 빼도 그 사람을 본문에서 멘션하면 멘션 알림을 받을 수 있다.

ActivityPub의 `inReplyTo`는 답글 관계이고 수신자 목록과 별개다. 공개·홈 답글은 확인된 본문 멘션과 명시 답글 대상(목록을 생략한 경우 원글 작성자)을 `cc`와 `Mention` 태그에 넣는다. 팔로워 공개는 해당 범위 안에서 주소를 `to`에 넣고, 지정 공개는 저장한 지정 수신자만 `to`와 `Mention`에 넣는다. 외부 서버가 `inReplyTo`를 보고 자체적으로 만드는 알림은 이 설정으로 끌 수 없다.

같은 검증 계정의 표시 이름과 소개를 저장하거나, 프로필을 유지하면서 기본 화면만 덱으로 바꿀 수 있다.

```sh
curl -fsS -b "$COOKIE_JAR" -H "Origin: $BASE_URL" \
  --json '{"display_name":"산책 기록","bio":"호숫가에서 쓴 글"}' "$BASE_URL/api/settings/profile"
curl -fsS -b "$COOKIE_JAR" -H "Origin: $BASE_URL" \
  --json '{"display_mode":"deck"}' "$BASE_URL/api/settings/display"
```
