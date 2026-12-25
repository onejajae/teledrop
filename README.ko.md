[한국어](README.ko.md) | [English](README.md)

# teledrop
개인용 파일 공유 플랫폼

## 소개

개인 기기에서 파일을 올려 두고 외부 PC에서 소유자 계정에 로그인하지 않고도 필요한 파일을 받을 수 있습니다. 웹과 단축어로 올린 파일은 모두 **나만 보기**로 시작합니다. 상세 화면에서 입력하기 쉬운 URL을 정하고 링크 공개 또는 비밀번호 공개로 바꾸세요. 설명에 쓴 메모도 파일과 함께 공개됩니다.

소유자 로그인은 브라우저 세션 쿠키를 사용하며 마지막 인증 응답 헤더를 보낸 때부터 15분 동안 유효합니다. 업로드는 저장을 마칠 때, 다운로드와 이어받기는 전송을 시작할 때 갱신됩니다. 로그아웃하면 해당 로그인에서 발급한 쿠키가 모두 무효가 됩니다. 전송 중인 파일은 끝까지 받을 수 있습니다. 만료 후 비공개 파일을 이어받으려면 다시 로그인하세요.

## Python 버전에서 전환하기

**기존 설치를 먼저 백업하세요.** Python 서버로의 쓰기를 중단하고 `database.db`와 저장 파일을 함께 보관하세요. Rust 서버는 SQLite의 `Drops` 테이블을 사용합니다. Python 버전의 `content` 테이블은 자동으로 변환되지 않습니다. 기존 DB를 그대로 연결하면 목록이 비어 보일 수 있습니다. 별도 디렉터리에서 필요한 파일을 다시 업로드하고 링크와 공개 범위를 확인하세요.

컨테이너 내부 포트는 `8000`에서 `8080`으로, 기본 공유 경로는 `/teledrop/share`에서 `/app/share`로 바뀌었습니다. 소유자 로그인 설정은 필수이며, 자동화에는 `POST /api/upload`와 API 키를 사용합니다.

## 설치

### 1. 사전 준비

* Docker

### 2. 사용자 비밀번호 해시 생성

1. 이미지의 `hash-password` 명령으로 Argon2id 해시를 생성합니다.

```bash
docker run --rm -it ghcr.io/onejajae/teledrop:latest hash-password
```

비밀번호를 두 번 숨김 입력하면 해시를 출력하고 종료합니다. 서버 설정이나 볼륨은 필요하지 않습니다.

> **주의사항:** `compose.yml`에 해시를 직접 작성할 때 모든 `$`를 `$$`로 바꿔야 합니다.
>
> ```yaml
> WEB_PASSWORD: '$$argon2id$$v=19$$m=65536,t=3,p=1$$<salt>$$<hash>'
> ```
>
> 위 값은 형식 예시입니다. 생성한 전체 해시를 사용하세요. `docker run --env`에서는 `$`를 바꾸지 않고 값을 작은따옴표로 감쌉니다.

2. `WEB_USERNAME`과 `WEB_PASSWORD`는 필수입니다. 설정하지 않으면 서버가 시작되지 않습니다. 사용자 ID는 대소문자를 구분합니다.

### 3. teledrop 실행

* `compose.yml` 작성 (권장)

```yaml
services:
  teledrop:
    image: ghcr.io/onejajae/teledrop:latest
    container_name: teledrop
    restart: unless-stopped
    ports:
      - 80:8080/tcp
    volumes:
      - <공유할_볼륨_또는_디렉토리>:/app/share
    environment:
      - TZ=Asia/Seoul
      - WEB_USERNAME=<로그인_ID>
      - WEB_PASSWORD=<해시된_로그인_비밀번호>  # $ 대신 $$ 사용
      - SHARE_DIRECTORY=/app/share
```

```bash
docker compose up -d
```

* 명령줄에서 실행

```bash
docker run --detach \
   --name teledrop \
   -p 80:8080 \
   --env WEB_USERNAME='<로그인_ID>' \
   --env WEB_PASSWORD='<해시된_로그인_비밀번호>' \
   --env SHARE_DIRECTORY='/app/share' \
   --restart unless-stopped \
   --volume '<공유할_볼륨_또는_디렉토리>:/app/share' \
   ghcr.io/onejajae/teledrop:latest
```

### 4. 옵션

* 리버스 프록시 뒤에서 실행

> 공유 URL과 쿠키에 원래 요청 스킴을 반영하고 오류 로그에 클라이언트 IP를 남기려면 `compose.yml`의 기존 환경변수 목록에 추가합니다.
>
> ```yaml
> environment:
>   - TELEDROP_FORWARDED_HEADERS=true
> ```
>
> 기본값은 비활성화입니다. 활성화하면 모든 프록시가 전달한 `X-Forwarded-Proto`와 `X-Forwarded-For`의 마지막 값을 신뢰하므로 앱에는 프록시를 통해서만 접근하도록 구성하세요. 프록시가 전달 헤더를 올바르게 설정해야 합니다.

* API 업로드 사용

> API 업로드를 사용할 때 인증 키를 설정합니다.
>
> ```yaml
> environment:
>   - TELEDROP_API_KEY=<API_키>
> ```
>
> `/api/upload` 요청의 `X-API-Key` 헤더에 같은 키를 전달합니다. 미설정 시 API 업로드는 401을 반환하며 웹 업로드는 계속 사용할 수 있습니다.

* 업로드 크기 제한 설정

> 기본적으로 웹과 API 모두 앱의 업로드 크기 제한이 없습니다. 제한하려면 양의 정수 바이트로 지정하세요. 아래는 1 GiB 예시입니다.
>
> ```yaml
> environment:
>   - MAX_UPLOAD_BYTES=1073741824
> ```
>
> 파일과 multipart 본문 전체에 적용하므로 실제 업로드 가능한 파일은 이보다 작습니다. 기존 설정도 계속 적용됩니다. 제한을 해제하려면 `MAX_UPLOAD_BYTES` 항목을 삭제하세요. 빈 값이나 `0`은 시작 오류가 납니다. 리버스 프록시의 제한과 디스크 여유 공간도 확인하세요.

* 비밀번호 해시 생성 자동화

> `--stdin`은 표준 입력의 첫 줄을 읽어 확인 입력 없이 해시만 출력합니다. 비밀번호를 명령 인자로 전달하지 마세요.
>
> ```bash
> docker run --rm -i ghcr.io/onejajae/teledrop:latest hash-password --stdin < /path/to/password.txt
> ```
>
> Compose 설정 후에는 `docker compose run --rm --no-deps teledrop hash-password`로 숨김 입력 방식도 사용할 수 있습니다.

환경변수 변경 후 `docker compose up -d`로 컨테이너를 재생성해 적용합니다.

## 직접 Docker 이미지 빌드

현재 소스로 이미지를 빌드할 수 있습니다.

```bash
docker build -t teledrop:local .
docker run --rm -it teledrop:local hash-password
```

실행 예시의 이미지 이름을 `teledrop:local`로 바꾸어 사용하세요.

## Rust로 로컬 실행

Node.js 24, rustup과 C 컴파일러를 설치한 뒤 저장소 루트에서 실행하세요. 비밀번호를 두 번 입력하면 서버에서 사용할 해시가 생성됩니다.

```sh
npm --prefix ui ci
cargo build --locked --release
export WEB_USERNAME=owner
export WEB_PASSWORD="$(target/release/teledrop hash-password)"
SHARE_DIRECTORY=.local/share TELEDROP_DATABASE=.local/share/database.db \
  TELEDROP_LISTEN=127.0.0.1:8080 target/release/teledrop
```

브라우저에서 `http://127.0.0.1:8080`을 여세요.

### 저장소와 수신 주소

- `TELEDROP_DATABASE`로 SQLite 파일을 지정합니다. 기본 경로는 작업 디렉터리 기준 `share/database.db`이며, 컨테이너에서는 `/app/share/database.db`입니다. `SHARE_DIRECTORY`만 변경해도 DB 경로는 바뀌지 않습니다.
- `TELEDROP_DATABASE`가 없을 때 기존 설정 `ConnectionStrings__DefaultConnection`도 읽습니다. 파일 경로(`Data Source`), `Mode`, `Cache`만 지원합니다. 기본값 `ReadWriteCreate`는 DB를 만들 수 있고 `ReadWrite`는 기존 파일만 엽니다. 서버는 시작할 때 DB에 써야 하므로 `ReadOnly`나 지원하지 않는 옵션이 있으면 시작을 중지합니다.
- 이미 `Drops` 테이블을 사용하는 설치에서는 같은 DB와 공유 디렉터리를 함께 지정하세요. 컨테이너 사용자 `1654:1654`가 두 경로에 쓸 수 있어야 합니다.
- 기본 수신 주소는 `0.0.0.0:8080`입니다. `TELEDROP_LISTEN`으로 주소를 설정하고, 명령행에서 `--urls http://127.0.0.1:8080`을 주면 그 값이 우선합니다. 여러 HTTP 주소는 세미콜론으로 구분합니다. HTTPS는 리버스 프록시에서 처리합니다.

[제품 설계와 ADR](docs/DESIGN.md) · [테스트 가이드](docs/testing.md)
