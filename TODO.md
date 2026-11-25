# TODO

## 연합 문서와 긴 글의 한도 재검토

- [ ] 실제 원격 문서에서 본문·HTML·`source`·태그·첨부 메타데이터의 크기를 확인해 수신할 긴 글의 범위를 정한다. 문서당 200 KiB, 참조 조회 합계 512 KiB, JSON 깊이 32·노드 10,000개, 원격 글 본문 5,000자, HTML 변환 입력 100,000바이트의 관계를 검토한다.
- [ ] 어떤 한도가 긴 글을 거부하는지 수신 `Create`와 원격 원문 조회에서 각각 확인한다. 선택한 한도의 경계와 초과 시 응답을 회귀 검사로 남긴다. [인박스](src/server/federation/inbox.rs) · [원격 조회](src/server/federation/fetch.rs) · [JSON 파서](src/server/federation/context.rs) · [글 수신](src/server/federation/receive.rs)

## 원격 이미지를 S3 캐시에서 제공

- [ ] 검증한 원격 이미지는 기존 S3 호환 객체 저장소에 캐시한다. `REMOTE_MEDIA_PROXY`는 브라우저에 이미지 바이트를 전달하는 앱 서버 경로의 사용 여부를 제어한다. 프록시를 끄면 공개 이미지는 S3 캐시의 제공 주소를 쓴다. 캐시가 비었거나 조회에 실패하면 자리 표시로 두고 원격 원본 URL로 대체하지 않는다.
- [ ] 글 첨부, 아바타·배너, 표시 이름의 원격 이모지에 적용하고 캐시 갱신과 정리를 검증한다. 팔로워·지정 수신자 글은 현재 열람 권한을 확인하고 공용 객체 URL과 원격 수신자 전용 URL을 노출하지 않는다. 두 설정에서 실제 브라우저 요청이 원격 원본 호스트로 나가지 않는지 확인한다. [첨부](src/server/federation/attachments.rs) · [프로필](src/server/federation/actor.rs) · [표시 이름 이모지](src/server/emojis/name.rs)
