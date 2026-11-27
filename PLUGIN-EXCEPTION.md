# PLUGIN-EXCEPTION — NyatiLake 공개 플러그인 인터페이스 추가 권한

이 버전부터 NyatiLake의 권리자가 자신의 호스트 코드에 대해 아래 추가 권한을 부여한다. 기본 라이선스는 [AGPL-3.0-only](LICENSE)이며 이 통지는 AGPL 원문을 수정하지 않는다.

## 목적

서버·브라우저 어느 쪽에서 실행하든, 독립적으로 작성되어 지정된 인터페이스만 사용하는 플러그인은 자신의 라이선스로 제공할 수 있다. 이 권한 자체는 런타임이나 API의 구현 여부를 보장하지 않는다.

## 적용 범위

- 이 권한은 **독립적으로 작성된 저작물**인 플러그인에게만 적용되며, 플러그인이 NyatiLake 호스트와 상호 동작하는 경로는 **지정된 공개 플러그인 인터페이스**(문서화된 공개 API 표면)로 한정된다.
- 정의된 공개 인터페이스를 벗어나는 부분에는 이 권한이 적용되지 않는다. 특히 다음에는 미치지 않는다:
  - NyatiLake 호스트 자체와 그 수정본 — AGPL 적용이 그대로다,
  - 플러그인에 묶리거나(embedded/bundled) 포함된 호스트 코드 — 마찬가지로 AGPL 적용이 그대로다,
  - 비공개(내부) API 결합 — 문서화되지 않은 내부 호출·심볼 의존성은 이 권한의 범위에 들지 않는다.

## 부여 문구 (영문 원문)

> Additional permission under GNU Affero General Public License version 3, section 7:
>
> You may develop and convey a plugin that is an independently written work and that interacts with NyatiLake solely through the public plugin interface designated in PLUGIN-EXCEPTION.md, under license terms of your choice for that plugin.
>
> You may use, combine, and convey the resulting combination, to the extent of the granting copyright holders' authority, without the combination being required to be licensed as a whole under the AGPL-3.0-only terms solely by reason of that combination.
>
> The plugin's own license terms govern the plugin. NyatiLake and its AGPL-covered material remain under the GNU Affero General Public License version 3, including its Corresponding Source requirements and section 13; the license(s) applicable to each other component of the combination remain unchanged.

## 호스트 의무 보존

이 권한은 플러그인의 인터페이스 사용에만 미친다. 호스트에 대해서는 Corresponding Source(§6)와 네트워크 상호 작용(§13)을 포함한 AGPL-3.0 의무가 그대로 적용되고, 제3자 라이선스 조건(예: Misskey 유래 표기가 남은 AGPL-only 부분)은 이 권한과 무관하게 전부 유지된다.

## 다운스트림 승계

임의 사항: 다운스트림 배포자는 자신이 배포하는 사본에 이 추가 권한을 그대로 둘 수도 있고, AGPL-3.0 §7에 따라 사본 전체 또는 일부에서 제거할 수도 있다.

## 지정된 인터페이스와 통지

공개 플러그인 인터페이스는 호스트가 **플러그인용으로 명시하여 배포하는** 패키지 매니페스트, 버전이 붙은 훅과 그 입력·반환 데이터, 공개 SDK로 한정한다. 일반 서버 함수, DB 스키마, 내부 Rust 모듈과 UI의 DOM 구조는 지정된 인터페이스가 아니다. 호스트 배포본에는 `LICENSE`와 이 통지를 함께 제공한다.

현재 지정된 인터페이스는 [v1 패키지 매니페스트](plugins/iscat/manifest.json)와 [텍스트 게스트 ABI](plugins/iscat/README.md#텍스트-게스트-abi)의 `compose-text/v1`·`display-text/v1`이다.

예외가 제3자의 권리를 대신 부여하지 않는다. Misskey에서 차용한 코드와 그 파생 플러그인(isCat 등)은 원래 AGPL 조건과 출처 표시를 유지한다. 독립 플러그인에는 그 패키지에 명시된 라이선스가 적용된다.
