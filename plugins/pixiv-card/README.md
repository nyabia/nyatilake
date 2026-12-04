# Pixiv 작품 링크 카드

[manifest.json](manifest.json)만 설치하는 선택 패키지다. 서버가 `https://www.pixiv.net/artworks/123` 형식의 공개 링크를 만나면 **Pixiv 작품 #123** 카드를 표시한다. 제목·작가·이미지·연령 등급을 추정하지 않으며 Pixiv나 이미지 CDN에 접속하지 않는다. 원문 링크는 그대로 남는다.

```sh
nyatilake extensions install plugins/pixiv-card --approve link-preview
nyatilake extensions list
```

중지하려면 목록의 현재 다이제스트를 `nyatilake extensions disable io.github.nyabia.pixiv-card <digest>`에 넘긴다. 일반 링크 카드는 계속 동작하지만 이 패키지의 표시는 다음 조회부터 사라진다. 기본 설치·자동 승인은 없다.

## 공개 선언: `note.link-card/v1`

매니페스트의 `link_preview`는 한 개만 가능하다. `point`는 `note.link-card/v1`, `host`는 소문자 ASCII DNS 이름(와일드카드 없음), `path_prefix`는 `/artworks/`처럼 슬래시로 시작하고 끝나는 소문자·하이픈 경로, `label`은 제어 문자를 제외한 1–100자의 일반 텍스트다. 호스트와 경로가 정확히 일치하고 접두사 뒤에 1–20자리 ASCII 숫자만 남을 때만 표시한다. 검색 문자열·프래그먼트·사용자 정보·비표준 포트는 허용하지 않는다. 여럿이 일치하면 활성 패키지 ID 오름차순으로 첫 선언을 쓴다.

승인된 `link-preview` 권한은 표시 문구만 결정한다. 서버가 대상 호스트와 숫자 ID를 확인하고 UI를 그린다. URL 재작성, 외부 요청, HTML/CSS/JavaScript, 사용자·노트 정보 전달, 로그인·연령 제한 우회는 지원하지 않는다. 새 공급자는 같은 형식의 독립 패키지로 설치할 수 있다. 패키지 라이선스: CC0-1.0.

[일반 미리보기 및 API](../../docs/link-cards.md)
