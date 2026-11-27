# isCat 1 — NyatiLake 글 작성·표시 확장

AGPL-3.0-only. 냥체 규칙은 syuilo와 misskey-project의 [Misskey `nyaize.ts`](https://github.com/misskey-dev/misskey/blob/5163caea120c901017eb52da17332939d527b8f2/packages/misskey-js/src/nyaize.ts)에서 가져왔다. [라이선스 전문](../../LICENSE). 귀 모양은 자체 CSS다.

하나의 독립 WebAssembly 모듈을 서버 작성과 웹 표시에 사용한다. 패키지에는 [매니페스트](manifest.json)와 `iscat.wasm`만 넣는다. 루트에서 아래 명령으로 모듈을 빌드하고, `target/wasm32-unknown-unknown/release/nyatilake_iscat.wasm`을 매니페스트 옆에 `iscat.wasm`으로 복사한다.

```sh
cargo rustc -p nyatilake-iscat --release --features guest \
  --target wasm32-unknown-unknown -- -C link-arg=--max-memory=4194304
```

운영자가 승인한 패키지만 레지스트리에서 읽는다. 원격 actor나 패키지가 보낸 JS는 실행하지 않는다. 매니페스트의 공개 `Person` 속성 술어가 참일 때만 각 훅과 호스트의 아바타 장식이 적용된다. `isCat`은 인증·수신자 선정·읽기 권한의 근거가 아니다.

서버의 Wasmtime 51.0.0은 [Cranelift 비트 패킹](https://rustsec.org/advisories/RUSTSEC-2026-0380.html)과 [AArch64 분기](https://rustsec.org/advisories/RUSTSEC-2026-0379.html) 수정 버전 범위에 속한다.

## 텍스트 게스트 ABI

- `on_start(role: i32) -> i32`는 인스턴스당 한 번 호출한다. 작성 역할·이벤트 ID는 `1` (`compose-text/v1`), 표시 역할·이벤트 ID는 `2` (`display-text/v1`)다. 이 호출 중에만 유일한 import `nyatilake.register(event: i32, handler: i32) -> i32`를 쓸 수 있다. 등록과 시작의 성공 반환값은 각각 `0`이다. 지원하지 않는 이벤트, 중복, 또는 다른 단계의 등록은 호스트가 무효화한다. `on_stop() -> ()`를 내보내면 정상 종료 시 호출될 수 있다.
- `memory`는 공유하지 않는 wasm32 메모리이며 최대 4 MiB를 선언해야 한다. 함수 참조 테이블은 최대 한 개이며 1024개 이내의 최대 크기를 선언해야 한다. `input_buffer() -> i32`가 가리키는 쓰기 영역에 호스트가 최대 65,536바이트를 쓴다. `dispatch(handler: i32, input_bytes: i32) -> i64`는 출력 바이트 수를 하위 32비트, 출력 시작 오프셋을 상위 32비트에 반환한다. 길이와 오프셋은 unsigned다. 결과는 입력의 네 배 이내이며 그 다음 호출 전까지 유효하다. WASI·파일·네트워크·DB·시계·인증 데이터는 제공하지 않는다.
- 작성 훅은 UTF-8 본문 하나를 받아 같은 형식으로 돌려준다. 호스트는 멘션·링크 대상·코드·이모지·MFM 구조, 크기와 작성 조건을 재검사한다. 게스트 실패 시 글을 발행하지 않는다. 내용 경고만 변경하면 기존 본문을 다시 변환하지 않는다.
- 표시 훅은 `[길이(u32 LE), UTF-8 조각]` 프레임을 여러 개 이어서 받으며 같은 수·순서의 출력 프레임을 돌려준다. 호스트가 링크·멘션·코드·서식과 이미 작성 시 변환한 로컬 글을 제외한다. 웹 Worker에서 같은 인스턴스를 재사용하되 계정·확장 버전이 바뀌면 폐기한다. 결과는 현재 화면의 해당 요청에만 적용하며 준비 중이거나 실패하면 원문을 표시한다.
