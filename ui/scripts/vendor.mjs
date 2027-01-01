import { createHash } from "node:crypto";
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
// htmx, PDF.js, Pretendard는 저장소에 커밋하지 않는다. npm install·ci 때마다 node_modules에서 다시 복사한다.
mkdirSync("wwwroot/js", { recursive: true });
cpSync("node_modules/htmx.org/dist/htmx.min.js", "wwwroot/js/htmx.min.js");

const source = "node_modules/pdfjs-dist";
const target = "wwwroot/js/pdfjs";
rmSync(target, { recursive: true, force: true });
mkdirSync(target, { recursive: true });
for (const name of ["pdf.min.mjs", "pdf.worker.min.mjs"])
    cpSync(`${source}/build/${name}`, `${target}/${name}`);
for (const name of ["cmaps", "standard_fonts", "wasm", "LICENSE"])
    cpSync(`${source}/${name}`, `${target}/${name}`, { recursive: true });

const fonts = "wwwroot/fonts";
rmSync(fonts, { recursive: true, force: true });
mkdirSync(fonts, { recursive: true });
const variable = "node_modules/pretendard/dist/web/variable";
// Keep the legacy regular font URL available to existing clients.
cpSync("node_modules/pretendard/dist/web/static/woff2/Pretendard-Regular.woff2", `${fonts}/Pretendard-Regular.woff2`);
// src/assets.rs serves a cacheable alias for each font using the first 20 SHA-256 hex digits.
const css = readFileSync(`${variable}/pretendardvariable-dynamic-subset.css`, "utf8")
    .replace(/url\(\.\/woff2-dynamic-subset\/([\w.-]+)\.woff2\)/g, (_, name) => {
        const data = readFileSync(`${variable}/woff2-dynamic-subset/${name}.woff2`);
        const hash = createHash("sha256").update(data).digest("hex").slice(0, 20);
        writeFileSync(`${fonts}/${name}.woff2`, data);
        return `url("/fonts/${name}.${hash}.woff2")`;
    });
writeFileSync(`${fonts}/pretendard.css`, css);
cpSync("node_modules/pretendard/dist/LICENSE.txt", `${fonts}/OFL.txt`);
