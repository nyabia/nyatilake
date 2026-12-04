# reCAPTCHA v2 체크박스

`signup-captcha` 권한을 선언하는 가입 확인 패키지입니다. 플러그인 코드 없이 NyatiLake의 Google reCAPTCHA v2 어댑터를 선택할 수 있게 합니다.

```sh
nyatilake extensions install plugins/recaptcha --approve signup-captcha
```

전용 위젯 호스트에 등록한 Google reCAPTCHA v2 체크박스 키를 준비하세요. 비밀 키는 `NYATILAKE_RECAPTCHA_SECRET`, 공개 사이트 키는 **관리 → 확장 기능 → 가입 CAPTCHA**에 설정합니다. reCAPTCHA v3 및 Enterprise 평가 API는 지원하지 않습니다. [위젯 배포 및 가입 확인 설정](../../docs/signup-captcha.md)
