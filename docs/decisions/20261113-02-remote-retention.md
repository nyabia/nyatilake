# 원격 구조화 데이터와 raw JSON·미디어의 보존

- 상태: `suggested`
- 첫 릴리스: 미출시

## 결정과 이유

서버가 이해한 원격 글 등 구조화된 비미디어 데이터는 기본적으로 보존한다.
나이·조회 빈도·캐시 만료만으로 글을 지우지 않는다. 불필요한 원격 raw JSON은
정리할 수 있고 원격 미디어 바이트는 저장 시점부터 정한 기간이 지나면 자동 정리한다.
사용자가 보던 글을 유지하면서 원격 표현과 미디어의 누적 비용을 조절하기 위한 구분이다.

raw JSON 없이도 본문·식별자·관계·공개 범위·삭제 상태 등 서버의 정상 동작에 필요한
정보가 남아야 한다. 검증된 삭제는 보존 원칙보다 우선하며 삭제된 글을 재수신으로 되살리지 않는다.
서명 검증에 사용한 원문 bytes, 중복 방지 receipt, 최신 객체 JSON을 같은 수명으로 취급하지 않는다.
원격 미디어를 정리한 뒤 원본이 사라지면 재확보가 불가능할 수 있다.
로컬 첨부의 처리 완료 보관본은 이 캐시 정책에 포함하지 않는다.

## 검토한 대안

나이 기준으로 원격 자료를 일괄 삭제하면 과거 대화가 끊긴다. 모든 원격 원본을 무기한 저장하면 재구성에 필요하지 않은 JSON과 미디어가 계속 쌓인다.

## 현재 구현과 남은 부분

원격 글을 나이로 자동 삭제하지 않는다. 최소 receipt와 종료된 발신 작업의 정리는 구현되어 있다. 최신 actor/object의 `raw_json` 정리는 아직 구현하지 않았다.

원격 미디어는 로컬 파일과 같은 버킷의 `remote-cache/`에 보관한다. [GoToSocial](https://docs.gotosocial.org/en/stable/admin/media_caching/)은 원격 캐시에 기본 7일을 적용하고, 글에 붙은 로컬 파일은 제외한다. [Mastodon의 정리 코드](https://github.com/mastodon/mastodon/blob/main/app/lib/vacuum/media_attachments_vacuum.rb)도 원격 캐시의 보존 기간과 미첨부 파일의 1일 정리를 구분한다. NyatiLake는 기본 7일, 변경이 드문 서버 아이콘은 기본 30일을 적용한다. 관리자 설정이나 별도 cron은 필요하지 않다.

서버 전체에 고정 용량이나 개수를 적용하면 활동이 많을수록 실질 보관 기간이 짧아진다. 아직 쓰는 사본을 밀어내면 원본 다운로드·검증·재인코딩·S3 쓰기가 반복된다. 앱 노드의 디스크 크기를 기준으로 공유 버킷의 사본을 내보내는 대신, 운영자는 실제 유입량과 만료 후 삭제 지연을 관측한다.

로컬 계정의 업로드 한도와 다른 서버가 배포한 파일의 수신 한도는 분리한다. [GoToSocial 기본값](https://docs.gotosocial.org/en/latest/configuration/media/)은 원격 첨부 40 MiB, 원격 이모지 100 KiB다. [Mastodon의 커스텀 이모지](https://github.com/mastodon/mastodon/blob/main/app/models/custom_emoji.rb)는 256 KiB 미만이고 [Misskey의 기본 역할](https://github.com/misskey-dev/misskey/blob/develop/packages/backend/src/core/RoleService.ts)은 파일당 30 MiB다. 역할 업로드 한도가 곧 원격 이모지 한도라는 뜻은 아니다. 격리된 이관 덤프에서 파일 크기와 대조된 로컬 이모지 118개의 최댓값은 490,142바이트였다. 대조된 원격 이모지 103개 중 3개는 2 MiB를 넘었고 최댓값은 4,802,245바이트였다. 나머지 원격 이모지의 실제 크기는 이 집계로 알 수 없다. [파일별 다운로드 상한](../api.md)은 컨테이너만 검사하는 영상·오디오와 그림을 구분한다. 압축 크기가 작은 이미지도 디코딩하면 클 수 있으므로 픽셀·프레임·동시 디코딩 예산은 별도로 유지한다.

구조: [저장소와 보존](../architecture.md#storage).
코드: [연합 스키마](../../migrations/2026-11-13-000004_federation/up.sql),
[수신](../../src/server/federation/receive.rs), [작업 정리](../../src/server/federation/delivery/mod.rs).
