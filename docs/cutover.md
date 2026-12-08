# Misskey 이관과 전환

이 절차의 완료 조건은 기존 도메인을 로컬 프록시로 연결했을 때, 이관된 계정으로 로그인하고 이전에 공유한 URL과 피어 관계를 그대로 사용할 수 있는 것이다. [제품 원칙](../CORE_PRINCIPLES.md) · [교체 결정](decisions/20261119-in-place-replacement.md)

아래 문서의 `nyatilake` 명령은 Dioxus 배포 디렉터리에서는 `./server`로 실행한다. 예를 들어 스키마를 적용할 때는 `./server migrate`를 사용한다.

## 원본 확보와 격리

DB 덤프, 기존 첨부·커스텀 이모지의 원본 저장소, 해당 시점의 설정과 키 보관 위치를 확보한다. DB 백업만으로 첨부 바이트를 복구할 수 없다. 덤프와 비밀값은 Git 밖에 두고 체크섬을 확인한다. 원본은 읽기 전용으로 마운트한다.

리허설은 별도 PG·NATS·S3와 외부 경로가 없는 네트워크에서 실행한다. 운영 도메인은 그 네트워크의 로컬 프록시로만 해석한다. HTTP 전달·메일·웹훅이 밖으로 나갈 수 없는지 확인한 뒤 원본을 연다. 원본 행을 셸 기록·로그·검증 보고서에 출력하지 않는다.

## 변환과 대조

1. 파일 헤더를 확인한다. SQLite면 읽기 전용 연결에서 스키마를 확인하고, PostgreSQL 아카이브면 목록을 확인한 뒤 격리된 원본 DB에 복원한다. 실제 테이블·열 이름과 데이터형으로 이관 매핑을 확정한다.
2. 로컬 계정과 원격 계정, 원본 글과 원격 캐시를 별도로 집계한다. 로컬 전용 플래그가 참인 글의 수를 제외 건수로 기록한다. 팔로워 공개 글과 로컬 타임라인에 노출되는 일반 글은 각각의 기존 공개 범위를 유지한다.
3. 계정·연합 키·팔로우·차단·뮤트·글·답글·리액션·첨부를 대상 DB와 대조한다. 제외한 원글에 대한 참조는 권한을 넓히거나 삭제된 본문을 되살리지 않아야 한다. 대상에 다시 이관했을 때 ID·건수·관계가 달라지면 전환을 보류한다.
4. 웹 URL과 ActivityPub URL을 각각 요청한다. 기존 URL·actor ID·object ID·key ID와 공개키 지문이 유지되는지 확인한다. 비로그인·팔로워·차단된 계정에서 공개/한정 글의 응답을 대조한다. 첨부 파일의 응답은 글과 같다고 가정하지 말고 [선택한 미디어 조회 방식](../CORE_PRINCIPLES.md#미디어-조회)과 대조한다. 키 원문은 출력하지 않는다.
5. 첨부·이모지의 객체 키와 바이트를 대조한다. 공개 미디어 URL을 실제로 열고, 선정한 표본의 내용과 대체 텍스트를 확인한다. 누락된 파일은 목록과 건수로 분리한다. 원본 파일 트리 대조와 S3 복원은 [첨부 복원 절차](cutover-media.md)를 따른다.
6. 운영 자료와 분리한 합성 계정으로 로컬 Mastodon·Misskey·GoToSocial에서 계정 조회, Follow/Accept, Create와 답글, 리액션/취소 및 삭제를 양방향으로 확인한다. 운영 계정이나 실제 팔로워에게 테스트 활동을 발송하지 않는다.

## PostgreSQL 리허설 실행

PostgreSQL 18의 새 격리 DB에 원본을 `pg_restore --no-owner --no-privileges`로 복원한다. 아래 SQL은 복원 직후 빈 대상 스키마를 만드는 단계다. 같은 이름의 스키마가 있는 운영 DB에는 실행하지 않는다.

```sql
BEGIN;
ALTER SCHEMA public RENAME TO mk;
CREATE SCHEMA public AUTHORIZATION pg_database_owner;
COMMIT;
```

Misskey 덤프의 원격 글에는 당시 발신자가 선택한 원문 형식이 보존되지 않는다. 이관 시 로컬 작성 글만 MFM으로 표시하고 원격 본문은 저장된 텍스트로 보존한다.

그 DB에 NyatiLake 서버의 `migrate` 명령으로 대상 스키마를 만든다. 웹·워커를 내린 상태에서 같은 격리 DB로 연결한 뒤 프로젝트 루트에서 실행한다. `public_origin`은 원래 ActivityPub 식별자를 구성하는 데 쓰인다. 이 SQL은 HTTP 요청을 보내지 않는다.

```sh
psql -X -v ON_ERROR_STOP=1 -v public_origin="$PUBLIC_ORIGIN" \
  -d "$REHEARSAL_DATABASE_URL" -f scripts/import-misskey.sql
```

이미 데이터가 있는 NyatiLake를 갱신할 때는 글쓰기와 기존 워커를 멈추고 마이그레이션을 적용한다. 새 웹이 공개 글의 공유 배달을 기록하기 전에 새 워커를 준비한다. 공유 배달 작업이 남은 DB를 이전 워커에 연결하면 수신자 검사가 달라질 수 있다. [배달 결정](decisions/20261121-public-follower-delivery.md)

글과 연합 객체의 외래 키는 새 대상에 일괄 적재한 뒤 원래 제약 정의로 전체 행을 검증하며, 이관은 한 트랜잭션에서 끝난다. 오류가 나면 대상 행은 롤백된다. 성공한 대상에 재실행하면 기존 계정을 확인하고 중단한다. 재현성 대조에는 같은 스냅숏과 빈 대상을 사용한다. 원본 AID·AIDX의 생성 시각과 유형별로 결정적인 UUID를 사용하며, 웹·연합 경로에는 기존 식별자를 유지한다. 원래 비밀번호 해시와 백업 시점의 인증 앱 설정을 함께 복원한다. 웹 세션과 외부 앱 토큰을 이관하지 않는다.

기존 이관 대상에 보류된 과거 글을 복구하려면 같은 원본을 `mk` 스키마에 준비하고 웹·워커를 멈춘 뒤 아래 명령을 실행한다. `public_origin`은 원래 인스턴스의 HTTPS 주소다.

```sh
psql -X -v ON_ERROR_STOP=1 -v public_origin="$PUBLIC_ORIGIN" \
  -d "$REHEARSAL_DATABASE_URL" -f scripts/import-misskey-history.sql
```

로컬 계정이 Misskey에서 즐겨찾기한 글은 개인 북마크로 옮긴다. 저장 시각이 같은 즐겨찾기끼리도 원본 즐겨찾기 ID 순서를 유지한다. 제외한 로컬 전용 글은 건너뛰고, 보류된 글의 북마크는 해당 글을 복원할 때 함께 옮긴다. 이관 후에는 북마크 목록을 열 때마다 계정의 현재 글 열람 권한을 확인한다. [북마크 이관](../scripts/import-misskey/bookmarks.sql)

아직 쓰기를 열지 않은 대상에서 `psql -X -v ON_ERROR_STOP=1 -f scripts/cutover/verify-bookmarks.sql`을 실행한다. 같은 DB의 `mk` 원본과 `public` 대상을 읽어 로컬 사용자별로 글·소유자·저장 순서가 양방향으로 일치하는지 검사하고 제외 이유별 건수를 표시한다. [복원 검증 SQL](../scripts/cutover/verify-bookmarks.sql)

북마크 지원 전에 만든 리허설 DB에서 기존 즐겨찾기를 검증하려면 원본 덤프를 새 대상 DB에 이관한다. 스키마 업데이트는 빈 북마크 테이블을 만든다.

지원하지 않는 인증 방식이나 권한 규칙이 발견되면 변환을 중단하고 원본과 지원 범위를 확인한다. 원래 운영자의 로컬 계정에 관리자 권한을 부여한다. 대상 공개 스키마를 분리해 배포하고 복원한 `mk` 원본은 격리 환경에 둔다.

## 전환과 되돌리기

1. 같은 시각의 DB·원본 버킷·도메인과 프록시 설정을 확보한다. 실제 전환 때에는 Misskey 웹·워커와 외부 쓰기 경로를 멈추고 최종 스냅숏으로 이 문서의 이관·대조를 반복한다. 기동할 때 원본 `mk` 스키마와 키 자료는 격리 환경에 둔다.
2. 프록시에서 GET·HEAD만 허용하고 다른 메서드는 재시도 가능한 503을 돌려준다. NyatiLake 웹 프로세스만 열고, 워커·S3 쓰기·운영 연합 발신을 닫아 둔다. 운영 요청은 이 프록시만 통과하게 한다. 같은 origin의 웹·AP URL·공개키·첨부·제한 글·익명 응답을 대조한다. 이 단계에서는 쓰기 전 Misskey 스냅숏으로 라우팅을 돌릴 수 있다. 쓰기 개방 후에도 제한된 변경을 Misskey에 되돌릴 운영이라면 첫 쓰기 전에 [Misskey 복귀 추적](cutover-misskey-rollback.md)을 설정한다. [NGINX 읽기 전용 설정](../scripts/cutover/read-only.nginx.conf)
3. 운영 백업 복구까지 확인하고 쓰기를 열 때 전환 시각·DB·버킷 세대를 함께 기록한다. 이 시점부터 최신 쓰기는 NyatiLake DB와 버킷에 있다. 장애가 나면 먼저 프록시를 닫고 모든 웹·워커의 처리가 끝날 때까지 기다린다. 연합 큐까지 포함한 최신 DB와 같은 시점의 버킷을 읽기 전용으로 확보한다.
4. 별도 **빈 DB와 빈 버킷**에 복구한 뒤 아래 검사를 실행한다. DB 연결은 `.pgpass` 또는 service 파일, S3 자격 증명은 `mc` 별칭에 둔다. 비교하는 두 서비스는 멈추고 이전과 같은 PostgreSQL 시간대·버전, 키·앱 버전을 사용한다. 기존 원본 버킷과 이전 도메인 경로도 별도로 유지한다.

```sh
umask 077
pg_dump -Fc -n public -d "$SOURCE_DB" -f "$SNAPSHOT_DIR/nyatilake.dump"
createdb -T template0 "$RECOVERED_DB"
psql -X -v ON_ERROR_STOP=1 -d "$RECOVERED_DB" -c 'DROP SCHEMA public RESTRICT'
pg_restore --single-transaction --exit-on-error --no-owner --no-privileges \
  -d "$RECOVERED_DB" "$SNAPSHOT_DIR/nyatilake.dump"
mc mb "$RECOVERED_BUCKET"
mc mirror "$SOURCE_BUCKET" "$RECOVERED_BUCKET"
python3 scripts/cutover/check-copy.py --source-db "$SOURCE_DB" --restored-db "$RECOVERED_DB" \
  --source-bucket "$SOURCE_BUCKET" --restored-bucket "$RECOVERED_BUCKET"
```

비교 도구는 전체 `public` 테이블의 기본키순 행 SHA-256, 버킷 키·크기·전체 객체 바이트의 SHA-256, 등록된 첨부·이모지의 실제 존재를 검사한다. 운영 역할/GRANT, 선택한 미디어 조회 방식에 맞는 S3 접근 정책, 암호화 키도 전환 직전과 같게 복원한다. 외부 전달을 막은 상태에서 복구한 서비스로 마지막 새 글, 세션·권한, 파일 내용, 이전 URL을 확인한다. 이전 워커의 접속을 차단한 뒤 검증한 서비스 하나에서만 쓰기와 전달을 재개한다. 원래 서버가 수락한 연합 활동은 같은 활동 ID로 재시도한다.

네트워크가 격리된 실제 Misskey와 NyatiLake 사이에서 같은 NGINX 주소를 왕복 전환했다. 읽기 전용 구간에 사이트 조회는 200, 로그인과 inbox POST는 503이었다. 별도 합성 인스턴스에서 쓰기를 연 뒤 팔로워 전용 글을 새로 작성했다. 서비스를 정지하고 PG와 Silo 버킷을 복사해 43개 테이블과 객체 9개의 전체 바이트를 대조했다. 같은 크기로 파일 내용을 바꾸면 검사가 실패했고, 원본으로 복구하면 통과했다. 복구된 앱에서 기존 세션으로 새 글과 첨부·움직이는 이모지를 다시 열었고 익명 세션에는 제한 글이 404였다. 운영 도메인·운영 피어로는 발신하지 않았다.

11월 21일 최적화 후보에서는 합성 계정 둘로 팔로우·북마크·팔로워 전용 글·민감 첨부를 만들고, 가로로 긴 PNG와 두 프레임 GIF를 커스텀 이모지로 등록했다. 웹·워커를 내리고 원본 DB 접속이 0인 상태에서 새 DB·비공개 버킷에 복원했다. 50개 테이블의 모든 행과 객체 3개의 키·크기·SHA-256이 일치했다. 복원한 앱에서 기존 세션 둘, 홈과 북마크, 글·첨부·두 이모지의 바이트를 다시 확인했다. 익명 요청은 비공개 글·첨부에 404, 북마크에 401, 버킷 직접 읽기에 403을 받았다.
