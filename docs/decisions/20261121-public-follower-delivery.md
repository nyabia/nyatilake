# 공개 글의 팔로워 배달을 같은 서버에서 합치기

- 상태: `implemented`

## 결정과 이유

일반 공개 `Note`를 `Create`로 보낼 때, 대상이 팔로워뿐이면 원격 actor가 알린 같은 origin의 `sharedInbox`에 한 번 보낸다. 공유 주소가 없거나 다른 origin이면 해당 actor의 개인 inbox를 쓴다. 로컬 DB에는 원래 대상 계정과 실제로 선택한 주소를 각각 보존한다. 재시도는 같은 활동 ID를 쓰고, 삭제도 이전 글을 보낸 주소로 전달한다. [ActivityPub 공유 수신함](https://www.w3.org/TR/activitypub/#shared-inbox-delivery)

공유 주소로 보내기 직전에는 글이 여전히 공개인지, 삭제되지 않았는지, 원래 대상 중 하나 이상이 그 주소에서 지금도 수신 가능한 팔로워인지 검사한다. 작성자·수신자의 정지, 차단, 도메인 정책, 인용 허가도 적용한다. 발송 전에 주소와 일치하는 actor는 개인·공유 inbox의 동등 검색 인덱스에서 찾고, 글의 수신자 기록과 현재 팔로우를 대조한다. 원격에서 수신하는 공개 활동의 `to`와 `cc`는 그대로 유지한다. 팔로워 전용·지정 수신·명시적 원격 멘션이나 답글 대상·투표 갱신은 기존 개별 배달을 쓴다. 개별 배달은 첨부 URL의 열람 권한을 뜻하지 않는다. [발송 대상 선정](../../src/server/federation/outgoing.rs) · [발송 전 확인: `public_follower`](../../src/server/federation/delivery/permit/mod.rs) · [비공개 첨부 결정](20261119-private-attachments.md)

## 검토한 대안

모든 활동을 계정별로 보내면 같은 서버에 서명·요청·재시도가 중복된다. 모든 공개 범위에서 공유 주소를 쓰면 개인에게 부여한 첨부 링크나 명시적으로 지정한 독자를 함께 처리하게 된다. 이번 변경은 팔로워 컬렉션에 전달하는 일반 공개 글로 범위를 한정한다. 배달은 기존 PostgreSQL outbox와 JetStream 워커에서 처리한다.
