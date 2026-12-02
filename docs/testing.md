# 개발과 테스트

프로젝트 루트에서 실행한다. Rust 버전은 `rust-toolchain.toml`에 고정되어 있다. 브라우저 자산과 테스트에는 Node.js 24와 npm을 사용한다.

```sh
npm --prefix ui ci
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
ui/node_modules/.bin/playwright install --with-deps chromium
npm --prefix ui test
```

Rust 테스트는 비밀번호 해시, 세션 서명과 만료, Slug, MIME, SQLite 마이그레이션 롤백, 파일 정리와 CLI를 검사한다. Playwright 테스트는 릴리스 바이너리를 임시 공유 디렉터리와 임의의 로컬 포트로 실행한다. 실행 파일 경로는 `TELEDROP_TEST_BINARY`로 지정할 수 있다.

`ui/tests/http.spec.mjs`는 API·세션 권한 범위, CSRF, 범위 다운로드, 업로드 실패 시 정리, 기존 EF SQLite 스키마와 파일, 재시작 뒤 세션과 데이터, 정적 자산의 조건부 요청을 검증한다. `ui/tests/browser.spec.mjs`는 한국어 화면과 언어 전환, 업로드·검색·정렬·수정·삭제, 응답 유실 뒤 복구, 비밀번호로 잠긴 PDF, JavaScript가 꺼진 브라우저의 일반 폼을 검증한다.

CSS를 수정한 뒤 `npm --prefix ui run build`를 실행한다. 로컬 서버 실행과 컨테이너 빌드는 [설치 문서](../README.ko.md)에 설명되어 있다.
