# 아바타 장식

아바타 위에 작은 테두리를 겹쳐 그리는 선택형 확장입니다. 기본 설치에 포함되지 않고, 직접 설치한 뒤에도 꺼져 있습니다. 패키지에는 실행 모듈이나 CSS가 없습니다. 기본 사진이나 이니셜, 프로필 배너는 바꾸지 않습니다.

```sh
nyatilake extensions install plugins/avatar-decorations --approve avatar-decorations
```

여러 복제본을 쓰면 먼저 모두 이 확장 지점을 지원하는 버전으로 올립니다. 관리 설정의 확장 목록에서 **아바타 장식**을 활성화합니다. 프로필 설정에서 금색·민트색 테두리나 **장식 없음**을 고를 수 있습니다. 공급할 테두리는 승인한 매니페스트의 `presets`에 한정되고 사용자는 이미지나 주소를 추가할 수 없습니다. **연동을 지원하는 다른 서버에도 공개**는 기본적으로 꺼져 있습니다. 이 선택은 우리 서버 화면에 보이는지 여부와 별개입니다.

## 피어와 주고받기

- **받기:** 운영자가 패키지 사본의 `avatar_decorations.peers`에 `https://peer.example`처럼 경로·끝 슬래시 없는 피어 출처를 적습니다(패키지당 최대 16곳). 최초 설치 전에 편집하거나 이미 설치했다면 `version`을 올리고 `nyatilake extensions update <디렉터리> --approve-new-capabilities`로 새 상대를 승인합니다. 빈 목록이면 외부 요청을 하지 않습니다. 이 목록은 제품 이름이나 와일드카드가 아닙니다.
- **보내기:** 연합이 켜진 NyatiLake의 `POST /api/users/show`는 `Content-Type: application/json`과 `{"username":"alice"}`만으로 로컬 사용자를 조회합니다(`host: null`도 허용). 공개 조회가 가능한 활성 로컬 계정의 ID·사용자 이름·`host:null`·`avatarDecorations`만 반환합니다. 공개를 선택하지 않거나 장식을 해제하면 빈 배열입니다. 원격 계정 조회, 인증 토큰, 팔로워·계정 설정·글·비공개 첨부는 제공하지 않습니다. 공개한 장식의 `id`와 HTTPS `url`이 배열에 들어갑니다. 상대가 원하면 이 주소를 다시 조회합니다. 새 연합 활동 유형이나 별도의 비공개 수신자 배달은 없습니다.
- **버터스콘:** [조회 코드](https://github.com/ZerglingGo/misskey/blob/cabe3275d8195ca65b9675ef08c7427cb2ae62b8/packages/backend/src/core/RemoteAvatarDecorationService.ts) · [사용자 조회](https://github.com/ZerglingGo/misskey/blob/cabe3275d8195ca65b9675ef08c7427cb2ae62b8/packages/backend/src/server/api/endpoints/users/show.ts) · [프로필 투영](https://github.com/ZerglingGo/misskey/blob/cabe3275d8195ca65b9675ef08c7427cb2ae62b8/packages/backend/src/core/entities/UserEntityService.ts) · [화면](https://github.com/ZerglingGo/misskey/blob/cabe3275d8195ca65b9675ef08c7427cb2ae62b8/packages/frontend/src/components/global/MkAvatar.vue). 조회는 ActivityPub 필드가 아니라 상대 홈 서버에 익명 `POST /api/users/show`를 보내는 방식입니다. 버터스콘은 로컬 조회에서 `host:null`과 `username`을 돌려주고 `avatarDecorations`에 `id`, `url`, 선택적인 `angle`, `flipH`, `offsetX`, `offsetY`를 담습니다. `scale`과 `opacity`는 CherryPick이 추가했고 버터스콘의 원격 사용자 저장·표시도 처리합니다. 현재 버터스콘의 알려진 서버 제품 허용 목록은 `misskey`, `cherrypick`, `sharkey`입니다. 이 목록에 `nyatilake`를 포함하도록 바꾼 피어와, 서로 허용한 NyatiLake끼리는 양방향으로 사용할 수 있습니다. 기본 버터스콘이 NyatiLake를 알려진 다른 제품으로 판단하면 가져가지 않습니다. NyatiLake는 다른 제품으로 위장하지 않습니다.

## 수신 범위와 캐시

원격 Actor가 기존 연합 검증을 마쳐 저장된 뒤 백그라운드에서만 조회합니다. 정확한 허용 출처, 해당 Actor의 사용자 이름, 응답의 로컬 계정 표기(`host:null`)를 확인합니다. 실제 Actor 주소가 응답에 있다면 동일해야 합니다. 게스트에게 보이지 않거나 차단된 계정, 상대가 로그인 요구(`requireSigninToViewContents`)로 표시한 계정에서는 가져오지 않습니다. 조회는 익명이고 자산은 HTTPS로만 받습니다. 리디렉션은 따라가지 않으며 기존 연결 시점 주소 검증·DNS·도메인 차단 정책을 사용합니다.

한 계정당 레이어 최대 4개, 조회 응답 256 KiB, 자산당 1 MiB입니다. 한 변 2,048픽셀 이하의 정사각형 정지 PNG·WebP·JPEG만 사용할 수 있습니다. 순서와 각도·반전·이동·크기·투명도를 적용해 호스트가 투명한 256픽셀 WebP 한 장으로 만듭니다. 아바타 너비 두 배 영역을 넘어가는 부분은 자릅니다. 애니메이션·SVG·임의 CSS·JS는 처리하지 않습니다.

원격 자료의 검증된 사본은 기존 원격 이미지 캐시의 저장 공간·만료 한도를 공유합니다. 정상 조회 뒤 12시간, 실패 뒤 1시간부터 다시 조회할 수 있습니다. 같은 자산 주소의 콘텐츠 변경은 캐시 만료 전까지 즉시 보이지 않을 수 있습니다. 렌더링이나 이미지 경로 요청은 원본을 조회하지 않습니다. 조회·디코딩·자산 제공이 실패하거나 호환되지 않으면 장식 없이 기존 아바타를 표시합니다. 확장을 끄면 새 조회와 제공을 멈추지만 이미 외부에 배달되거나 공개 저장소에 캐시된 기존 파일을 회수할 수는 없습니다.

## 격리 검증 절차

1. 운영 데이터 없이 두 개의 테스트 인스턴스와 공개 HTTPS 테스트 주소를 준비합니다. 상대는 별도 NyatiLake 또는 이 기능이 있는 버터스콘으로 두고, 패키지의 `peers`에 시험 상대 출처만 적습니다. 별도 버터스콘에서 NyatiLake 수신까지 확인하려면 위 제품 허용 목록을 수정하고 원격 아바타 장식 표시를 켭니다.
2. 설치 직후 설정에 장식 항목이 없고 외부 조회도 없는지 확인합니다. 활성화한 뒤 **금색 테두리**를 고르면 이 서버의 프로필·글·알림 아바타에서 보이지만 익명 `POST /api/users/show`의 `avatarDecorations`는 비어 있어야 합니다. 공개 옵션을 저장한 뒤 같은 요청은 테두리의 `id`와 이 서버의 이미지 URL만 추가해야 합니다. `host`에 다른 서버 이름을 넣거나 비공개 게스트 모드·정지 계정을 대상으로 하면 응답을 얻을 수 없어야 합니다.
3. 시험 사용자끼리 서로를 검색해 Actor를 연합으로 가져옵니다. 백그라운드 처리 뒤 상대의 프로필과 글에서 프레임을 확인합니다. 브라우저 네트워크에는 NyatiLake의 `/avatar-decoration/…`(또는 설정된 객체 저장소로의 응답)만 보이고 상대의 URL로 나가는 브라우저 요청이 없어야 합니다. 원본 서버 접근 로그에서 계정당 `users/show`가 화면을 새로 열 때마다 실행되지 않는지도 확인합니다.
4. 새 시험 사용자 응답에 없는 필드, 잘못된 `host`, 지나치게 큰 파일, 404 또는 SVG를 각각 넣습니다. 새 조회 뒤 기본 사진이나 이니셜만 남아야 합니다. 확장을 끄면 표시와 익명 조회가 중단되어야 합니다. 테스트 피어의 로컬 장식·보류·공개 해제는 다음 조회나 캐시 만료 뒤 확인하며, 저장 성공이나 HTTP 2xx만으로 상대 화면까지 확인됐다고 처리하지 않습니다.
