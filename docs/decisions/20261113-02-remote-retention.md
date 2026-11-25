# 원격 구조화 데이터와 raw JSON·미디어의 보존

- 상태: `suggested`
- 첫 릴리스: 미출시

## 결정과 이유

서버가 이해한 원격 글 등 구조화된 비미디어 데이터는 기본적으로 보존한다.
나이·조회 빈도·캐시 만료만으로 글을 지우지 않는다. 불필요한 원격 raw JSON은
정리할 수 있고 원격 미디어 바이트는 별도의 용량 제한·자동 정리 대상이다.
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

원격 미디어는 로컬 파일과 같은 버킷의 `remote-cache/`에 보관한다. [GoToSocial](https://docs.gotosocial.org/en/stable/admin/media_caching/)은 원격 캐시에 기본 7일을 적용하고, 글에 붙은 로컬 파일은 제외한다. [Mastodon의 정리 코드](https://github.com/mastodon/mastodon/blob/main/app/lib/vacuum/media_attachments_vacuum.rb)도 원격 캐시의 보존 기간과 미첨부 파일의 1일 정리를 구분한다. NyatiLake는 저장 시점부터 7일을 적용해 매일 같은 원본을 다시 받지 않는다. 기존 용량·개수 상한에 먼저 닿으면 일찍 회수할 수 있다. 관리자 설정이나 별도 cron은 필요하지 않다.

구조: [저장소와 보존](../architecture.md#storage).
코드: [연합 스키마](../../migrations/2026-11-13-000004_federation/up.sql),
[수신](../../src/server/federation/receive.rs), [작업 정리](../../src/server/federation/delivery.rs).
