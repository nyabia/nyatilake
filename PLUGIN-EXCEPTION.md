# PLUGIN-EXCEPTION — AGPL-3.0 §7 플러그인 추가 권한 초안 (확인 대기)

**상태: 초안이며 발효되지 않았다.** [LICENSE](LICENSE)의 원문과 라이선스 메타데이터는 그대로이고, 이 문서만으로는 어떤 권한도 부여되지 않는다. 발효 시에도 AGPL 원문은 수정하지 않고 별도 예외 통지로 수록한다.

## 목적

미래에 명시적으로 문서화될 공개 플러그인 인터페이스를 쓰는 플러그인만을 대상으로, AGPL-3.0 §7에 따른 추가 권한(예외 조항)을 좁은 범위로 부여하는 초안이다. 호스트 쪽 면제 사항은 두지 않는다. 서버·클라이언트 측 확장 모두에 중립이고, Wasmtime 등 특정 런타임을 전제하지 않는다.

## 적용 범위

- 이 권한은 **독립적으로 작성된 저작물**인 플러그인에게만 적용되며, 플러그인이 NyatiLake 호스트와 상호 동작하는 경로는 **지정된 공개 플러그인 인터페이스**(문서화된 공개 API 표면)로 한정된다.
- 정의된 공개 인터페이스를 벗어나는 부분에는 이 권한이 적용되지 않는다. 특히 다음에는 미치지 않는다:
  - NyatiLake 호스트 자체와 그 수정본 — AGPL 적용이 그대로다,
  - 플러그인에 묶리거나(embedded/bundled) 포함된 호스트 코드 — 마찬가지로 AGPL 적용이 그대로다,
  - 비공개(내부) API 결합 — 문서화되지 않은 내부 호출·심볼 의존성은 이 권한의 범위에 들지 않는다.

## 부여 문구(영문 원문 초안)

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

## 발효 전 사람이 확인할 사항

현재 **지정된 공개 플러그인 인터페이스가 없다.** 발효 전에 다음을 확정한다.

1. **부여 주체와 근거**: §7은 각 부여자가 해당 재료에 대한 권한을 가진 범위에서만 추가 조건을 허용하므로, 기여자 범위(CLA/DCO 등)와, 타인 귀속 AGPL-only 부분(예: `crates/nyatilake-mfm`, 연합 코드의 Misskey 유래 코드)을 통한 권한 범위를 확인한다.
2. **파일·자료 범위**: 권한이 적용되는 파일/산출물 경계와 지정된 공개 인터페이스의 문서 위치.
3. **통지 형식**: LICENSE 원문은 그대로 두고, 유효한 부여에 필요한 통지(해당 소스 파일 헤더 통지 등)의 방식과 위치를 결정한다.

이 확정이 끝날 때까지 이 문서를 라이선스 변경으로 해석하지 않는다.
