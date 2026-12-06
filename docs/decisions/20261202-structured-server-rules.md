# 서버 규칙은 순서 있는 항목으로, 약관은 별도 문서로

상태는 `implemented`다. [Mastodon의 공개 Rule 형식](https://docs.joinmastodon.org/entities/Rule/)은 규칙의 고유 ID, 짧은 규칙(`text`), 자세한 설명(`hint`), 번역을 구분한다. [규칙 모델](https://github.com/mastodon/mastodon/blob/main/app/models/rule.rb)은 본문을 300자로 제한하고 표시 순서를 ID와 별도로 관리한다.

NyatiLake에서는 관리자가 규칙 한 줄과 선택적인 설명을 함께 작성한다. 공개 목록 번호는 현재 순서이고 `/rules#rule-…`의 ID는 규칙 자체를 가리킨다. 번호를 링크에 쓰면 순서 변경 후 엉뚱한 규칙을 안내하게 된다. 신고 처리·다국어 번역·Mastodon API 호환은 이 형식의 전제가 아니다.

기존 규칙 평문은 공개 목록의 안내문으로 남긴다. 줄바꿈이나 번호를 보고 자동 분할하면 관리자가 쓴 문단의 의미가 달라질 수 있다. 항목을 쓰지 않는 서버는 전과 같은 문서를 제공한다. 이용약관과 개인정보처리방침도 기존 평문을 유지한다. 마크다운 편집기를 넣는 것만으로는 항목의 정체성과 순서를 구분할 수 없다.

[저장 모델](../../src/models/site.rs) · [정책 조회·저장](../../src/server/site.rs) · [공개 페이지](../../src/ui/legal.rs) · [API](../api.md)
