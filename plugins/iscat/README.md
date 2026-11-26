# isCat 1 — NyatiLake 글 작성·표시 확장

AGPL-3.0-only. 냥체 규칙은 syuilo와 misskey-project의 [Misskey `nyaize.ts`](https://github.com/misskey-dev/misskey/blob/5163caea120c901017eb52da17332939d527b8f2/packages/misskey-js/src/nyaize.ts)에서 가져왔다. [라이선스 전문](../../LICENSE). 귀 모양은 자체 CSS다.

패키지 한 개에서 서버용 독립 WebAssembly 모듈과 웹 클라이언트에 링크하는 표시 코드를 만든다. 원격 actor가 보낸 코드를 설치하거나 서버·브라우저에서 평가하지 않는다. `cargo build -p nyatilake-iscat --release --features guest --target wasm32-unknown-unknown`으로 서버 훅 모듈을 단독으로 만들 수 있다. 배포용 호스트는 같은 소스를 빌드해 Wasmtime에서 실행한다.

서버의 Wasmtime 51.0.0은 [Cranelift 비트 패킹](https://rustsec.org/advisories/RUSTSEC-2026-0380.html)과 [AArch64 분기](https://rustsec.org/advisories/RUSTSEC-2026-0379.html) 수정 버전 범위에 속한다. 배포 시 운영자가 빌드한 게스트만 실행한다.

## 공개 훅 `compose-text/v1`

호스트가 등록한 게스트의 `memory`에서 UTF-8을 주고받는다. 모든 오프셋과 바이트 길이는 unsigned i32다. `input_buffer() -> i32`로 시작 위치를 얻어 최대 65,536바이트를 쓰고 `filter(input_bytes: i32) -> i32`를 호출한다. 반환값은 출력 길이이며 `output_buffer() -> i32`가 그 시작 위치다. 출력은 입력의 네 배 이내의 올바른 UTF-8이어야 한다. 입력이 비어 있지 않은데 출력 길이가 0이면 실패다. 게시 요청마다 독립 인스턴스를 쓰고 연료와 선형 메모리(4 MiB)를 제한한다. WASI·파일·네트워크·DB·시계·서명 키는 제공하지 않는다. 게스트 실패 시 작성자를 대신해 다른 본문을 발행하지 않는다.

로컬 사용자가 프로필에서 고양이 모드를 켜면 새 글을 검증한 뒤 이 훅을 실행하고 결과를 다시 검증한다. URL·계정·이모지 코드·코드 구간 보존은 이 플러그인의 동작이다. 수신 글은 원문을 바꾸지 않는다. 검증한 원격 `Person.isCat`에 따라 렌더링 직전에만 본문을 변환한다. 웹용 Rust 라이브러리는 `text(&str) -> String`과 `compose(&str) -> String`을 제공한다. `isCat`은 공개 프로필 정보이며 인증·수신자 선정이나 읽기 권한의 근거가 아니다.
