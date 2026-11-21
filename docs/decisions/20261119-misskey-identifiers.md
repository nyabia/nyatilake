# 원래 URL과 내부 정렬 키 보존

상태는 `implemented`다.

기존 이용자가 저장한 글 링크와 다른 서버가 참조하는 actor·object·서명 키를 교체 후에도 사용할 수 있어야 한다. 이관한 로컬 계정과 글은 Misskey의 식별자를 별도로 저장한다. 브라우저와 ActivityPub 요청이 같은 URL을 쓰면 Accept 헤더에 맞는 표현을 제공한다. 로컬 키 쌍은 복원하고 원격 계정·글에는 원래 원격 URI를 사용한다. 새로 만든 계정과 글은 NyatiLake의 식별자 체계를 따른다.

타임라인·답글 페이지의 내부 키에는 AID·AIDX에서 읽은 밀리초와 원본 ID·객체 종류에서 결정한 값을 담는다. 같은 원본을 빈 대상에 다시 이관했을 때 내부 참조가 같고 새 글과도 같은 시간순 커서를 쓸 수 있다.

원래 ID를 내부 기본키에 그대로 넣으면 문자열 정렬이 기존 UUID와 시간순으로 섞이지 않는다. 모든 URL을 새 UUID로 리다이렉트하면 피어의 actor·object·key 식별자 일치 검사와 기존 서명이 깨질 수 있다.

[도메인 교체 결정](20261119-in-place-replacement.md) · [식별자 변환](../../scripts/import-misskey/identifiers.sql) · [연합 식별자](../../src/server/federation/identity.rs) · [URL 처리](../../src/server/federation/legacy.rs) · [검증과 제한](../cutover.md)
