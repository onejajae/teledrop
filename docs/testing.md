# 개발과 테스트

저장소 루트에서 실행한다. Rust 버전은 `rust-toolchain.toml`에 고정되어 있다. SQLite를 빌드하려면 C 컴파일러가 필요하다. 브라우저 자산과 테스트에는 Node.js 26과 npm을 쓴다.

```sh
npm --prefix ui ci
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
ui/node_modules/.bin/playwright install --with-deps chromium
npm --prefix ui test
```

스타일이나 템플릿의 클래스를 바꾼 뒤에는 `npm --prefix ui run build`로 `ui/wwwroot/css/app.css`를 갱신한다. 템플릿과 번역은 Rust 바이너리에 들어가므로 수정한 뒤에는 릴리스 바이너리도 다시 빌드한다. Playwright는 임시 공유 디렉터리와 로컬 임의 포트로 서버를 실행한다. 다른 실행 파일을 쓸 때는 `TELEDROP_TEST_BINARY`를 지정한다. 로컬 실행과 컨테이너 빌드는 [설치 문서](../README.ko.md)를 따른다.

## CI와 이미지 게시

[GitHub Actions](../.github/workflows/ci.yml)에서 Rust 검사와 Linux 이미지 두 개의 빌드를 병렬로 실행한다. AMD64는 `ubuntu-26.04`, ARM64는 `ubuntu-26.04-arm`에서 네이티브로 빌드한다. 두 이미지 모두 실행 명령과 공유 디렉터리 쓰기 권한을 확인한다. HTTP·브라우저 테스트는 AMD64 이미지에서 추출한 릴리스 바이너리를 사용한다. CI는 CSS를 다시 빌드하고 커밋한 파일과 다르면 실패한다.

Rust 검사에서는 Cargo 의존성과 컴파일 결과를 재사용한다. Docker는 아키텍처별로 BuildKit 캐시를 분리하고 중간 레이어까지 저장한다. [Dockerfile](../Dockerfile)은 `rust-toolchain.toml`에 지정한 Rust를 설치하고 Cargo 명세와 잠금 파일만으로 의존성을 컴파일한 뒤 임시 실행 파일과 해당 빌드 기록을 제거한다. 소스·템플릿·번역이 바뀌면 앱을 다시 빌드하고, 웹 자산만 바뀌면 Rust 빌드 레이어를 재사용할 수 있다.

PR에서는 이미지를 러너에만 로드한다. `main`에서는 아키텍처별 이미지를 태그 없이 GHCR에 올리고 각 다이제스트로 검증한다. 모든 검사가 성공해야 두 다이제스트를 묶어 `latest`와 `sha-<커밋 앞 7자리>` 태그를 갱신한다. 실행 시간은 첫 빌드와 캐시가 채워진 이후 빌드를 구분해서 비교한다.

## 일곱 가지 결정의 회귀 검사

| [설계 결정](DESIGN.md) | 검증할 동작 | 주된 검사 |
| --- | --- | --- |
| 1. 접근 URL | 업로드 뒤 주소 변경, 중복·예약어 거부, 재사용된 주소에서 이전 파일의 수정·삭제 방지 | [브라우저](../ui/tests/browser.spec.mjs), [저장소](../src/storage.rs) |
| 2. 파일명과 메모 | 목록에서 메모 본문 제외, 긴 메모의 웹·API 처리 | [저장소](../src/storage.rs), [호환성](../ui/tests/compatibility.spec.mjs) |
| 3. 공개 범위 | 비공개 생성, 소유자의 직접 접근, 비밀번호 확인과 변경, 기존 잠금 해제 무효화 | [HTTP](../ui/tests/http.spec.mjs), [브라우저](../ui/tests/browser.spec.mjs) |
| 4. 소유자 세션 | 899초·900초 경계와 갱신 후 만료, 세션 쿠키 속성, Range·HEAD 갱신, 업로드 완료 시각과 전송 중 로그아웃, 복사한 쿠키 무효화, 다른 기기의 세션 유지, 별도 1시간 잠금 해제 | [인증](../src/security.rs), [HTTP](../ui/tests/http.spec.mjs) |
| 5. 단축어 API | 키와 로그인 세션의 권한 분리, multipart 형식과 비공개 응답 | [HTTP](../ui/tests/http.spec.mjs) |
| 6. 업로드 크기 | 미설정 시 프레임워크 한도 초과와 1 GiB 초과 요청 수락, 명시한 상한과 잘못된 설정, 연결 중단 후 임시 파일·DB 정리 | [HTTP](../ui/tests/http.spec.mjs), [호환성](../ui/tests/compatibility.spec.mjs) |
| 7. 부분 갱신 | 정렬한 목록의 2페이지와 스크롤 유지, 뒤로·앞으로 가기, 미디어와 초안, 늦은 응답·오류 복구, 중복 및 자동 제출 방지, JavaScript 없는 폼 | [파일 이동](../ui/tests/navigation.spec.mjs), [상호작용](../ui/tests/interactions.spec.mjs), [브라우저](../ui/tests/browser.spec.mjs) |

파일 이동만 여러 브라우저에서 확인할 때는 다음 명령을 쓴다.

```sh
ui/node_modules/.bin/playwright install chromium firefox webkit
npm --prefix ui test -- tests/navigation.spec.mjs --browser all
```

## 큰 파일과 실제 만료 시간 확인

기본 테스트에서는 시각을 지정해 만료 경계를 검사한다. 브라우저에서는 세션 만료 시 80 MiB와 2 KiB 파일의 전송을 차단하고 재로그인 후 선택을 유지하는지 확인한다. HTTP 테스트에서는 업로드 본문을 나누어 보내고 마지막 조각을 보낸 시각과 갱신 쿠키를 비교한다. 업로드는 웹·API로 실제 3 MiB를 보내고, 1 GiB 초과 요청은 `Expect: 100-continue`로 수락 여부를 확인한다. 매번 큰 파일을 저장하거나 15분을 기다릴 필요가 없다.

릴리스 전 실제 전송도 확인하려면 별도 DB와 임시 공유 디렉터리로 로컬 서버를 실행한다. 운영 데이터나 인증 정보는 쓰지 않는다.

1. `MAX_UPLOAD_BYTES`를 생략한다. 웹과 API로 각각 1 GiB가 넘는 파일을 전송한다. 한쪽은 `Content-Length`를 보내고 다른 쪽은 청크 전송을 쓴다. 두 파일 모두 비공개인지, 원본과 저장된 파일의 크기와 SHA-256이 같은지 확인한다.
2. 비공개 파일의 전송을 시작해 일부만 읽고 연결을 유지한다. 그때 받은 소유자 쿠키를 두 클라이언트에 복사한다. 하나는 그대로 두고 다른 하나는 2분 뒤 `Range` 요청을 보내 갱신 쿠키를 받는다.
3. 최초 요청에서 15분이 조금 지난 시점에 두 클라이언트로 다시 `Range`를 요청한다. 가만히 둔 쪽은 로그인으로 이동하고 갱신한 쪽은 `206`으로 요청한 범위를 받는다. 처음 열어 둔 연결에서도 나머지를 읽고 원본 전체와 비교한다.

## 그 밖의 회귀 범위

Rust 테스트는 MIME, 파일 아이콘과 크기, 번역 키와 자리표시자, 파일 정리와 CLI를 검사한다. HTTP와 브라우저 테스트는 SQLite가 잠긴 상태의 로그인·갱신·로그아웃과 서버 재시작 후 소유자 세션 무효화, CSRF, 프록시와 언어 헤더, 수신 주소 설정, 주소 재사용 시 ETag와 날짜를 검증하는 범위 다운로드, 오류 추적, 정적 자산 캐시, 한국어·영어 전환, 모바일 배치, PDF 미리보기와 실패 시 다운로드를 포함한다.

[대기열 테스트](../src/password_queue.rs)는 파일 비밀번호 작업 한 건이 실행 중이고 두 건이 대기 중일 때 초과 작업을 거절하고 로그인은 계속 처리하는지 확인한다. [HTTP 테스트](../ui/tests/http.spec.mjs)는 로그인과 잠금 해제 요청을 동시에 보내 두 경로 모두에서 `429`와 `Retry-After`를 확인하고 대기열이 비면 다시 요청한다.

`hash-password` 출력과 파일 비밀번호를 설정할 때 저장한 해시에서 `m=65536,t=3,p=4`를 확인한다. 비밀번호 검증에는 기존 `p=1` 해시와 Node.js에서 독립적으로 생성한 `p=4` 해시를 사용한다. Rust에서는 공백·한글·NUL을 포함한 입력과 잘못된 해시를, HTTP에서는 로그인과 파일 잠금 해제의 성공·실패를 확인한다. 성능 비교는 같은 호스트에서 같은 테스트 해시를 쓰는 릴리스 컨테이너를 한 번에 하나씩 실행한다. 세 번 예열한 뒤 새 세션으로 15회 이상 로그인하고 `POST /login` 응답 시간과 CPU 사용량을 함께 비교한다.
