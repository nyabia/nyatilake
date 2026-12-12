# 오늘의 날씨

선택 설치 패키지입니다. 서버와 웹 파일을 같은 버전으로 배포하고, 웹 프로세스 환경에 공개해도 되는 대표 지역을 직접 지정하세요. 위치 권한이나 방문자의 IP는 사용하지 않습니다.

```sh
NYATILAKE_WEATHER_CITY=서울
NYATILAKE_WEATHER_LATITUDE=37.5665
NYATILAKE_WEATHER_LONGITUDE=126.9780
NYATILAKE_WEATHER_EFFECT=auto
```

위도는 -90~90, 경도는 -180~180입니다. 이름과 두 좌표 중 하나라도 없거나 유효하지 않으면 조회하지 않습니다. `NYATILAKE_WEATHER_EFFECT`는 `off`(기본값), `auto`(현재 강수에 따라 비 또는 눈), `rain`(비일 때만), `snow`(눈일 때만) 중 하나입니다. 맑거나 해당 강수가 없으면 효과가 없습니다. 설정을 바꾼 후 웹 프로세스를 재시작하세요.

```sh
nyatilake extensions install plugins/weather --approve deck-widget
nyatilake extensions list
```

관리 → 확장에서 패키지가 활성화되어 있는지 확인하세요. 덱의 위젯 칼럼에 **오늘의 날씨**를 추가하면 관측값이 표시됩니다. 배경 효과는 위젯 배치와 관계없이 승인된 활성 패키지 및 효과 설정으로 켜지며, 덱의 칼럼 사이 배경에만 보입니다. 시스템의 동작 줄이기를 켜면 효과는 표시하지 않습니다. 패키지를 끄거나 제거하면 위젯과 효과가 사라집니다(열린 화면은 다음 갱신 때 반영). 효과만 끄려면 `off`를 지정하세요.

서버가 지정 좌표의 현재 기온과 날씨 코드를 HTTPS로 [Open-Meteo](https://open-meteo.com/)에서 가져옵니다. 이 서비스는 서버 IP와 지정 좌표를 받습니다. [이용 조건](https://open-meteo.com/en/terms)을 확인하고 사용 환경에 맞는 이용 권한을 확보하세요. 위젯에 출처를 표시합니다. 응답은 프로세스별로 최대 10분 캐시하고 실패 시 1분 뒤 다시 시도합니다. 앱 브라우저는 외부 날씨 서비스에 직접 접속하지 않습니다.
