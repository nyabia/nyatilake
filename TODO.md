# TODO

## 연합 문서와 긴 글의 한도 재검토

- [ ] 실제 원격 문서에서 본문·HTML·`source`·태그·첨부 메타데이터의 크기를 확인해 수신할 긴 글의 범위를 정한다. 문서당 200 KiB, 참조 조회 합계 512 KiB, JSON 깊이 32·노드 10,000개, 원격 글 본문 5,000자, HTML 변환 입력 100,000바이트의 관계를 검토한다.
- [ ] 어떤 한도가 긴 글을 거부하는지 수신 `Create`와 원격 원문 조회에서 각각 확인한다. 선택한 한도의 경계와 초과 시 응답을 회귀 검사로 남긴다. [인박스](src/server/federation/inbox.rs) · [원격 조회](src/server/federation/fetch.rs) · [JSON 파서](src/server/federation/context.rs) · [글 수신](src/server/federation/receive.rs)
