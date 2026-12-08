# 결정 기록

작업을 시작할 때 아래에서 변경과 관련된 기록만 읽는다. 현재 사용법은 [README](../../README.md), 장기 원칙은 [설계 원칙](../../CORE_PRINCIPLES.md), 모듈과 데이터 흐름은 [아키텍처](../architecture.md)에 있다.

| 기록 | 상태 | 한 줄 요점 |
|---|---|---|
| [20261113-C01 · 초기 외부 API](pending-compaction.md#20261113-c01) | `superseded` | Misskey 클라이언트 호환 정책을 도메인 내 교체 계약으로 대체했다. |
| [20261113-C02 · 데이터와 전달](20261113-compacted.md#20261113-c02) | `implemented` | PG에 원본·outbox를 기록하고 NATS로 전달·복구한다. |
| [20261113-C03 · 연합 입력](20261113-compacted.md#20261113-c03) | `implemented` | 서명·객체 소유권과 입력·조회 예산을 서버에서 검사한다. |
| [20261113-C04 · 초기 첨부 저장소](pending-compaction.md#20261113-c04) | `superseded` | fs/S3 이중 지원을 OpenDAL S3 단일 계약으로 좁혔다. |
| [20261113-C05 · MFM](20261113-compacted.md#20261113-c05) | `implemented` | 서버·WASM이 Rust 파서와 AST를 공유한다. |
| [20261113-C06 · 웹 화면](20261113-compacted.md#20261113-c06) | `implemented` | 덱과 1칼럼이 작성 모달·실시간 상태를 공유한다. |
| [타임라인 확장](20261113-01-timeline-growth.md) | `suggested` | 최근 캐시와 PG의 과거 조회를 같은 커서·권한 경계로 잇는다. |
| [원격 자료 보존](20261113-02-remote-retention.md) | `suggested` | 구조화된 글을 보존하고 raw JSON과 미디어 캐시는 별도로 정리한다. |
| [기존 도메인에서 교체](20261119-in-place-replacement.md) | `implemented` | 웹 URL·연합 식별자 보존을 교체 기준으로 정하고 클라이언트 API와 저장소 범위를 정리했다. |
| [이관 식별자](20261119-misskey-identifiers.md) | `implemented` | 이전 웹·연합 URI와 서명 키를 보존하고 내부 페이지 커서를 시간순으로 유지한다. |
| [기존 미디어 주소](20261119-legacy-media-urls.md) | `implemented` | 외부 서버가 받은 경로와 공개 정책을 보존하며, 내부 버킷·객체 키는 독립적으로 전환한다. |
| [원격 비공개 첨부](20261119-private-attachments.md) | `implemented` (앱 프록시의 로컬 파일) | 개인별 링크 검사는 앱이 로컬 사용자의 제한 첨부를 제공할 때 적용한다. 원격 사본과 S3 직접 조회는 [미디어 조회 원칙](../../CORE_PRINCIPLES.md#미디어-조회)을 따른다. |
| [분할 WASM 공유 데이터](20261119-split-wasm-data.md) | `implemented` | 공개 화면의 공유 데이터를 초기 WASM에서 읽고 앱·관리 모듈은 지연 로딩한다. |
| [본문 상속과 UI 상대 단위](20261119-relative-ui-sizing.md) | `implemented` | 본문은 루트에서 정한 크기를 상속하고 주변 조작과 레이아웃도 사용자 글꼴과 함께 커진다. |
| [글 조작과 설정 탐색](20261120-note-actions-and-settings.md) | `implemented` | 글에서 리노트와 인용을 직접 실행하고 설정은 주소가 있는 섹션으로 나눈다. |
| [커스텀 이모지 원본과 교체](20261120-emoji-originals.md) | `implemented` | 원본과 공개 주소를 보존하고 버전별 S3 키를 통해 같은 이름의 이미지를 교체한다. |
| [웹 UI 문구의 국제화](20261120-fluent-ui.md) | `implemented` | 로그인과 이모지 선택기부터 서버·브라우저가 같은 한국어 Fluent 리소스를 사용한다. |
| [후보 분포에 따른 피드 조회](20261121-timeline-indexes.md) | `implemented` | 홈은 후보 밀도에 따라 두 인덱스 경로를 쓰고 로컬 공개 글은 쓰기 시점에 인덱싱한다. |
| [공개 글의 팔로워 배달](20261121-public-follower-delivery.md) | `implemented` | 일반 공개 글은 같은 서버의 팔로워에게 공유 inbox로 한 번만 보내고, 발송 시점에 자격을 다시 확인한다. |
| [처음 보는 원격 원문](20261121-public-note-context.md) | `implemented` | 리노트와 답글의 공개 원문을 원본 서버에서 확인하고 직접 배달과 한 글로 합친다. |
| [앱 탐색과 노트 주소](20261121-app-navigation.md) | `implemented` | 주소는 노트를 식별하고, 현재 덱에서 돌아갈 열은 방문 기록에 둔다. 앱과 공개 프로필은 각자의 WASM에서 렌더링한다. |
| [초대 링크를 통한 가입](20261121-invitation-signup.md) | `implemented` | 공개 가입을 닫아도 초대 링크로 가입할 수 있으며, 계정 생성과 초대 횟수 차감을 함께 확정한다. |
| [첫 웹 가입자의 관리자 권한](20261121-first-administrator.md) | `implemented` | 첫 로컬 계정이 생성되면 초기 설정이 끝나며 이후 가입은 기존 권한을 따른다. |
| [ActivityStreams 확장 처리](20261125-activitystreams-extensions.md) | `implemented` | 독립 확장 정의만 무시하고 고정 프로파일의 의미를 바꾸는 입력은 거부한다. |
| [확장 패키지와 실행 경계](20261127-extension-package.md) | `suggested` (일부 구현) | 텍스트 훅·첨부 액션·덱 위젯과 선언형 운영·가입·링크 카드가 구현됐다. 범용 분석 워커와 RPC는 제안이다. |
| [서버 규칙의 항목과 순서](20261202-structured-server-rules.md) | `implemented` | 기존 평문을 안내문으로 보존하고 개별 규칙에는 순서와 독립적인 링크를 부여한다. |

## 작성과 상태

다시 판단하는 비용이 큰 선택은 `YYYYMMDD-name-name.md`로 기록한다. 날짜는 기록일이며 파일명을 추적용 ID로 유지한다. 기존 기록의 ID도 보존한다. 한 기록에 상태, 결정, 이유, 검토했지만 선택하지 않은 대안, 관련 결정·구현 링크를 적는다.

| 상태 | 적용 기준 |
|---|---|
| `suggested` | 제안, 합의 후 구현 대기, 검토용 프로토타입까지 포함한다. |
| `implemented` | 정식 코드·문서·작업 절차에 반영됐다. 실제 검증 결과와 미검증 범위는 따로 적는다. |
| `superseded` | 후속 결정이 대체했거나 폐기했다. 후속 링크 또는 폐기 이유를 적는다. |

## 이동과 압축

1. 개별 결정 파일과 `YYYYMMDD-compacted.md`를 합쳐 50개를 정리 기준으로 삼는다. 이 색인과 `pending-compaction.md`는 세지 않는다.
2. 대체·폐기된 결정은 원래 ID로 만든 앵커, 결정과 이유, 선택하지 않은 대안, 후속 결정 또는 폐기 이유와 함께 `pending-compaction.md`로 옮긴다. 원문 파일을 읽을 수 있는 Git 커밋을 확인한 뒤에만 기존 파일을 정리한다. 한 압축본에 유효한 결정이 남아 있으면 해당 항목은 유지한다.
3. 대기 기록을 `YYYYMMDD-compacted.md`로 압축하고 대기 파일을 비운다. 압축본에는 원래 ID별 앵커·상태·핵심 이유·배제한 대안·후속 결정·원문 커밋을 보존한다.
4. 이동할 때마다 색인과 본문의 링크를 새 파일·앵커로 고치고 확인한다. 유효한 결정만 100개를 넘으면 관련 기록을 묶되 각 결정의 상태와 현재 계약을 유지한다.
