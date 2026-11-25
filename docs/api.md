# 웹 API

웹은 같은 origin의 Dioxus server function과 세션 쿠키를 사용한다. 아래 경로는 자체 웹의 현재 인터페이스다. 외부 서버는 [ActivityPub 경로](../README.md#연합-경계)를 사용한다. 전체 파라미터와 응답 타입은 [서버 함수](../src/api.rs)와 [공유 타입](../src/models.rs)에서 확인한다.

| 동작 | 경로 | 권한과 결과 |
|---|---|---|
| 서버 정보·공개 피드 | `GET /api/site`, `GET /api/public-preview` | 로그인 없이 서버 정보와 최신 공개 글을 조회한다. 서버 정보의 `software_url`은 공개 홈의 제품 링크에 적용된 주소다. 피드는 최대 여섯 개를 반환한다. 공개 홈은 그중 두 개까지, 비로그인 `/app`은 여섯 개까지 표시한다. |
| 소프트웨어 링크 설정 | `GET /api/admin/site`, `POST /api/admin/site` | 관리자가 서버 일반 설정의 `input.software_url`에 인증 정보 없는 HTTP(S) 절대 주소를 최대 2,048바이트까지 지정한다. 빈 문자열로 저장하면 기본 주소로 돌아간다. 생략하거나 `null`을 보내면 기존 값을 유지한다. 조회 결과가 `null`이면 기본 주소를 사용 중이다. |
| 설치한 PWA 열기 | `GET /launch` | 세션이 유효하면 `/app`, 비로그인이면 서버 소개 `/`로 307 응답한다. 시작 주소의 응답은 캐시하지 않는다. |
| 공개 가입 | `POST /api/signup` | 같은 origin에서 `username`, `password`를 받는다. `GET /api/site`의 `initial_setup`이 참이면 최초의 성공한 가입이 관리자 계정과 세션을 만든다. 초기 설정 뒤에는 `registration_open`이 참일 때 일반 계정을 만든다. 가입 응답의 `is_admin`에서 실제 역할을 확인할 수 있다. 닫힌 가입은 403, 중복 아이디는 409다. 관리자는 `POST /api/admin/site`의 `input.registration_open`으로 변경한다. 이 필드를 생략하면 기존 값이 유지된다. 선택 필드 `group`이 `general`, `policies`, `storage`일 때에는 해당 설정만 저장하고 현재 전체 설정을 반환한다. 기존 호출에서 그룹을 생략하면 전체 설정을 갱신한다. |
| 로그인·로그아웃 | `POST /api/login`, `POST /api/logout` | 로그인은 `username`, `password`와 인증 앱이 설정된 계정의 6자리 `code`를 받는다. 웹에서는 ‘인증 앱 코드 입력’을 펼쳐 이 값을 입력한다. 같은 origin에서 세션을 생성하거나 폐기한다. |
| 내 비밀번호 변경 | `POST /api/settings/password` | 로그인한 사용자가 같은 origin에서 `current_password`, `new_password`를 제출한다. 새 비밀번호는 12자 이상, UTF-8 기준 1,024바이트 이하다. 성공하면 모든 이전 세션을 폐기하고 응답 쿠키로 새 세션을 발급한다. 기존 SSE 연결은 30초 주기의 세션 확인에서 만료를 감지한다. 인증 앱 설정은 유지한다. |
| 멘션 자동완성 | `GET /api/mentions/suggestions?query` | 로그인한 사용자가 이름이나 `이름@서버앞부분`으로 최대 8개 계정을 찾는다. 차단·뮤트·정지 계정과 차단된 서버를 제외하고 저장된 계정에서만 조회한다. |
| 회원 목록 | `GET /api/admin/members?after` | 관리자가 로컬 회원의 가입 시각과 상태를 확인한다. 계정명 순으로 최대 30명씩 읽는다. |
| 초대 링크 관리 | `GET /api/admin/invitations?before`, `POST /api/admin/invitations`, `POST /api/admin/invitations/revoke` | 관리자 전용이다. 발급은 양의 정수 `max_uses`를 받아 `id`와 전체 `url`을 한 번 반환한다. 목록에는 사용 횟수·한도·폐기 상태가 표시된다. 폐기는 `id`를 받는다. |
| 초대 가입 | `POST /api/signup/invitation/check`, `POST /api/signup/invitation` | 유효성 확인은 `token`을 받고 횟수를 소비하지 않는다. 가입은 `username`, `password`, `token`을 받아 계정 생성과 사용 횟수 증가를 함께 처리한다. |
| 타임라인·알림 | `GET /api/feed`, `GET /api/notifications`, `GET /api/stream` | 로그인한 계정의 읽기 권한을 적용한다. `kind`가 `home`이면 홈, `local`이면 로컬 공개 글, `social`이면 두 목록의 합집합을 반환한다. 소셜에도 같은 가시성·차단·뮤트·커서 조건을 적용하고 같은 글은 한 번 포함한다. 피드는 최신 20개를 반환하고, 더 읽을 글이 있으면 `next_cursor`를 다음 요청의 `before`로 넘긴다. 현재 읽고 있는 범위의 상한은 `ceiling`으로 고정할 수 있다. 초기 페이지를 읽고 SSE 변경 신호를 구독한다. 답글·멘션 알림의 `text`는 내용 경고가 있으면 경고 제목을, 없으면 본문을 최대 140자로 반환한다. 텍스트가 비어도 연결된 글의 ID를 제공한다. 각 항목의 작성자는 아바타 주소를 함께 담는다. 로컬 작성자는 첨부와 같은 `/media/{id}` 주소이고, 원격 작성자는 보관된 검증 값으로 프록시를 켠 계정은 `/profile-media/{계정ID}/avatar`, 끈 계정은 조건을 만족한 공개 직접 HTTPS 주소를 넣는다. 원격 작성자의 아바타는 페이지에서 실제로 조립되는 서로 다른 원격 작성자만큼 한 번의 묶음 조회로만 첨부하고, 피드를 조립하는 동안 원격 주소로 새로 가져오지 않는다. 순수 리노트의 열람 가능한 원글 작성자도 같은 값을 쓴다. 저장된 아바타가 없는 계정은 값 없이 제공되어 기존대로 대체 표시로 남는다. |
| 북마크 | `GET /api/bookmarks`, `POST /api/bookmarks` | 로그인한 계정이 저장한 글을 최신 저장순으로 20개씩 받는다. 다음 페이지는 응답의 `next_cursor`를 `before`로 전달한다. 쓰기는 `note_id`와 원하는 `bookmarked` 값으로 저장·해제하며, 같은 요청을 재시도할 수 있다. 글을 읽을 때의 `bookmarked` 값은 현재 요청자의 저장 상태다. |
| 글·답글 | `POST /api/notes`, `GET /api/notes/{id}`, `GET /api/notes/{id}/replies` | 작성에는 세션과 재시도 시 재사용할 `request_id`가 필요하다. 조회에는 현재 공개 범위를 적용한다. 글과 답글 목록의 경로에는 22자리 Base62 ID, 기존 UUID, 이관한 Misskey ID를 사용할 수 있다. 이관된 투표는 선택지 순서·집계·복수 선택 여부·마감 시각, 요청자 본인의 과거 선택을 반환한다. 글 응답의 선택 필드 `source_url`에는 원격 글의 웹 원문 주소가 들어간다. 작성자 서버와 일치하는 웹 주소가 없으면 저장된 객체 URI를 사용한다. 로컬 글과 출처를 확인할 수 없는 글은 이 필드를 생략한다. 선택 필드 `html`에는 읽을 수 있는 원격 글의 HTML 원문을 서버가 한 번 파싱한 타입 블록 목록이 들어가고, 화면은 본문을 이 목록으로 그린다. 발신이 `text/html` 원문을 보낸 원격 글만 파싱하며 로컬 글과 HTML이 아닌 원문은 기존 텍스트 렌더링을 그대로 쓴다. 파싱 예산을 넘긴 글도 필드를 생략해 텍스트로 표시한다. 선택 필드 `source_site`에는 사이트 표시 이름 `name`과 캐시된 원격 아이콘의 유무 `has_icon`이 들어간다. |
| 원격 사이트 아이콘 | `GET /site-icons/{host}` | 원격 홈페이지가 알린 매니페스트나 아이콘 링크에서 가져와 캐시한 WebP 이미지를 반환한다. 캐시에 없으면 404를 반환한다. |
| 다이렉트 | `POST /api/notes` | `visibility: "specified"`로 게시하면 본문의 MFM 계정 멘션에서 최대 32명의 수신자를 구한다. 코드·plain 텍스트는 제외한다. 기존 클라이언트가 비어 있지 않은 `recipient_handles`를 보내면 그 명시 목록을 사용한다. 다이렉트 답글은 원래 참여자 범위에서 배달한다. |
| 인용 | `POST /api/notes` | `quote_id`는 공개 원문의 내부 ID다. 자신의 공개 글에 `allow_quotes: true`를 지정하면 다른 계정이 카드로 인용할 수 있다. 기본값은 false다. 카드 표시 권한을 확인할 수 없는 원문은 링크로 게시한다. |
| 투표 | `POST /api/notes`, `POST /api/polls/vote` | 작성할 때 `poll.choices` 2~10개, `multiple`, 선택적인 `expires_in_seconds`를 보낸다. 기표는 `note_id`와 0부터 시작하는 `choice`를 받고 현재 집계를 반환한다. |
| 검색 | `GET /api/search?q=…&kind=accounts`, `kind=notes` | 로그인한 세션에서 2~100자와 최대 8개 단어를 검색한다. 계정·글 결과는 최대 20개이며 `before`에 `next_cursor`를 넘겨 이어 읽는다. |
| 리노트·취소 | `POST /api/renotes`, `POST /api/notes/delete` | 리노트는 공개 일반 글의 내부 `note_id`, `visibility`(public/home), 재시도용 `request_id`를 받는다. 반환한 내 리노트 ID를 삭제하면 취소된다. 피드 항목의 `id`와 `author`는 리노트 활동에 속한다. 순수 리노트에서 열람 가능한 원글은 선택 필드 `renote_target`으로 한 단계만 제공한다. 원글에 답글·리액션을 달거나 북마크할 때는 `renote_target.id`를 사용한다. 인용의 원문 요약은 `renote`에 들어간다. |
| 커스텀 이모지 찾기 | `GET /api/emojis?q=…&after=…`, `GET /api/emojis/matches?names=…` | 카탈로그는 공개 이름과 이관한 별칭을 부분 검색한다. 응답의 `categories`는 해당 페이지에서 그룹이 지정된 이름과 그룹명의 대응표다. 각 페이지에 이름을 최대 32개 반환하며 다음 요청의 `after`에 `next_cursor`를 넣는다. `matches`는 쉼표로 구분한 정확한 이름 중 공개된 이름만 반환한다. |
| 리액션 | `POST /api/reactions` | `note_id`와 `emoji`(Unicode 또는 로컬 `:이름:`)를 받는다. 계정당 글 하나에 하나를 설정하며 `emoji: null`로 취소한다. |
| 이모지 등록·교체 | `POST /api/admin/emojis/{name}` | 같은 origin에서 로그인한 관리자가 Dioxus FileStream으로 한 개의 이미지를 보낸다. 원본 형식·크기·프레임을 보존한다. 선택적 쿼리 `category`로 그룹을 지정한다. 생략하거나 비워서 교체하면 기존 그룹을 유지한다. |
| 원격 글의 본문 이모지 | `GET /remote-note-emoji-icons/{note_id}/{name}` | 해당 글을 읽을 수 있고 발신자의 Emoji 태그가 MFM 또는 HTML 본문의 이모지와 일치할 때 로컬 주소로 제공한다. HTML에서는 코드와 일반 이미지 설명을 텍스트로 유지한다. 응답은 공유 캐시에 저장하지 않는다. |
| 관계 | `POST /api/follow`, `GET /api/relationships/{user_id}`, `POST /api/relationships` | 로그인한 계정이 팔로우·차단·뮤트를 바꾼다. 승인 대기는 `follow_pending`으로 반환한다. 대기 중 `following: false`를 전송하면 요청을 취소한다. |
| 팔로우 승인 | `POST /api/settings/follow-approval`, `GET /api/follow-requests?before=…`, `POST /api/follow-requests/respond` | 설정은 `locked`를 받는다. 받은 요청은 커서로 이어 읽으며, 당사자가 `request_id`와 `approve`로 응답한다. |
| 프로필·화면 설정 | `GET /api/settings`, `POST /api/settings/profile`, `POST /api/settings/display` | 로그인한 로컬 계정의 프로필은 `display_name`·`bio`를 저장하고 갱신된 계정을 반환한다. 화면 설정은 `display_mode` 한 필드만 저장하고 `single` 또는 `deck`을 반환한다. 기존 일괄 저장 경로 `POST /api/settings`도 지원한다. |
| 원격 계정 | `POST /api/relationships/resolve` | 연합이 활성화됐을 때 로그인한 계정이 `@사용자@서버` 또는 원격 actor URL로 프로필을 조회한다. WebFinger에서 받은 계정 이름과 actor ID를 검증한다. 프로필 해석에 영향을 주지 않는 ActivityStreams 확장은 무시한다. 검증된 원격 Person을 다시 받을 때 원격 계정의 표시 이름과 소개만 갱신한다. 표시 이름은 최대 50자이며 비면 계정 이름을 쓰고, 소개는 최대 500자다. 로컬 계정은 자신의 값을 유지한다. 원격 계정의 아바타·배너는 아래 `GET /profile-media/` 행의 규칙으로 제공한다. |
| 첨부 | `POST /api/media/upload`, `GET /media/{id}` | 업로드는 세션이 필요하다. 글을 쓸 때 `attachment_alts`와 `sensitive_attachment_ids`를 첨부별로 지정한다. 게시 전에는 소유자, 게시 후에는 글을 읽을 수 있는 웹 세션에 제공하며 공개 글은 익명으로 읽을 수 있다. 단일 바이트 범위 읽기는 206, 범위를 벗어나면 416이다. |
| 수신한 원격 첨부 | `GET /remote-media/{id}` | 글을 볼 수 있을 때 로컬 주소로 제공한다. `REMOTE_MEDIA_PROXY`가 켜져 있으면 발신 주소를 검증해 가져오고 캐시한다. 이미지 최대 4 MiB, 음성·동영상은 `MAX_UPLOAD_BYTES`와 16 MiB 중 작은 값까지다. GIF·APNG·애니메이션 WebP, MP4·MOV·MKV·WebM, Ogg·Opus·MP3를 지원한다. 단일 범위 읽기를 지원하며 실제 재생 가능한 코덱은 브라우저에 따른다. 프록시가 꺼져 있으면 서버가 미디어를 가져오지 않고 이 로컬 주소는 캐시 여부와 관계없이 항상 404다. 공개·홈 범위 글의 첨부는 인증 정보가 없고 공개 가능한 발신의 HTTPS 주소를 그대로 넘기고 브라우저가 자기 출처에서 직접 요청한다. 제한된 글의 첨부는 수신자 전용 주소를 다른 열람자에게 나눠 주지 않도록 사용 불가로 표시한다. |
| 원격 비공개 첨부 | `GET /ap/media/{id}` | 발송된 개인별 URL에 들어 있는 수신자와 증명이 필요하다. GET·범위 요청 때마다 현재 권한을 확인하며, 권한이 사라지면 404를 반환한다. |
| 프로필 사진·배너 | `POST /api/settings/profile-media`, `GET /avatar/@사용자` | 로그인한 사용자가 자신의 업로드 ID를 `slot`(avatar 또는 banner)과 `media_id`로 지정한다. null로 제거한다. 아바타는 로컬 전체 핸들로도 조회할 수 있다. 기본 아바타 계정은 `/identicon/계정@호스트`에서 PNG를 제공한다. |
| 원격 프로필 사진·배너 | `GET /profile-media/{계정ID}/{slot}` | 원격 계정 전용이며 연합과 `REMOTE_MEDIA_PROXY`가 모두 켜져 있을 때 제공한다. `slot`은 avatar 또는 banner다. 계정이 요청자에게 보여야 하며 정지·차단 서버·게스트 모드·상호 차단을 적용한다. 저장된 Person의 icon과 image 선언을 근거로 발신 주소에서 가져와 소독하며, 실제로 라스터 이미지로 확인된 내용만 반환한다. 선언의 형식(mediaType)은 생략할 수 있고 실제 bytes로 판별한다. 볼 수 없거나 기준을 넘지 못하면 제공하지 않는다. 프록시가 꺼져 있으면 원격 계정의 아바타·배너 필드에 검증한 공개 직접 주소(인증 정보와 조각이 없는 일반 HTTPS)가 그대로 들어가고 브라우저가 해당 출처로 자기 출처에서 직접 요청한다. |
| 표시 이름 이모지 | `Account.name_emojis`, `GET /remote-name-emoji-icons/{계정ID}/{이모지이름}` | 계정 응답은 `display_name` 문자열을 그대로 읽기 가능한 레이블로 두고, 이름 안에서 이미지로 그릴 수 있는 `:이름:`의 `{name,url}` 목록을 선택 필드로 함께 보낸다. 대상은 등록된 로컬 이모지나 검증된 원격 계정 문서의 Emoji 태그와 일치하는 이름뿐이다. 프로필, 피드 글의 작성자·리노트 줄과 검색 결과에서 사용한다. 로컬 이름은 기존 이모지 주소를 쓰고, 원격 이름은 프록시가 꺼져 있을 때 조건을 만족한 직접 HTTPS 주소만 넘기며, 켜져 있을 때는 계정별 경로로 제공하고 계정의 열람 조건과 기존 원격 이미지와 같은 검사를 적용한다. 목록이 없으면 이름은 그대로 텍스트로만 보인다. |
| 이모지 외부 주소 | `GET /emoji-icons/{name}`, `GET /emojis/{name}`, `GET /emoji/{name}.webp` | `/emoji-icons/`는 실제 형식의 원본 이미지를 제공한다. 연합을 활성화하면 공개 로컬 이모지의 ActivityPub 객체도 제공한다. 기존 웹 이미지 경로는 기존 `{name}.webp`·`{name}@..webp` 및 별칭 `{name}@.webp`를 받는다. `?static`은 정지 이미지, `?badge`는 배지다. |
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

글 상세는 첫 요청에서 원글과 답글 첫 페이지를 받는다. 로그인한 뷰어가 답글을 게시하거나, 화면에 열린 원글의 답글 수가 SSE로 바뀌면 같은 세션으로 답글을 다시 조회한다. `NOTE_ID`는 원글의 내부 ID다.

```sh
curl -fsS -b "$COOKIE_JAR" "$BASE_URL/api/notes/$NOTE_ID/replies"
```

같은 검증 계정의 표시 이름과 소개를 저장하거나, 프로필을 유지하면서 기본 화면만 덱으로 바꿀 수 있다.

```sh
curl -fsS -b "$COOKIE_JAR" -H "Origin: $BASE_URL" \
  --json '{"display_name":"산책 기록","bio":"호숫가에서 쓴 글"}' "$BASE_URL/api/settings/profile"
curl -fsS -b "$COOKIE_JAR" -H "Origin: $BASE_URL" \
  --json '{"display_mode":"deck"}' "$BASE_URL/api/settings/display"
```
