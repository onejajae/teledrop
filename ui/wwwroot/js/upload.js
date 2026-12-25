function initializeUpload() {
    const form = document.getElementById("upload-form");
    if (!form) return;
    const fileInput = document.getElementById("upload-file");
    const uploadZone = document.getElementById("upload-zone");
    const prompt = document.getElementById("upload-prompt");
    const fileName = document.getElementById("upload-filename");
    const dropError = document.getElementById("upload-drop-error");
    const progressWrap = document.getElementById("upload-progress-wrap");
    const progress = document.getElementById("upload-progress");
    const progressLabel = document.getElementById("upload-progress-label");
    const login = document.getElementById("upload-login");
    const submit = document.getElementById("upload-submit");

    const imagePreview = document.getElementById("upload-preview");
    const videoPreview = document.getElementById("upload-video");
    const uploadIcon = document.getElementById("upload-icon");
    const fileIcon = document.getElementById("upload-file-icon");
    const uploadCard = document.getElementById("upload-card");
    let previewUrl;
    form.addEventListener("htmx:before:cleanup", () => {
        if (previewUrl) URL.revokeObjectURL(previewUrl);
    }, { once: true });
    const syncSelectedFile = () => {
        const selectedFile = fileInput.files?.[0];
        if (previewUrl) URL.revokeObjectURL(previewUrl);
        imagePreview.hidden = true;
        videoPreview.hidden = true;
        imagePreview.removeAttribute("src");
        videoPreview.removeAttribute("src");
        uploadIcon.hidden = Boolean(selectedFile);
        fileIcon.hidden = !selectedFile || selectedFile.type.startsWith("image/") || selectedFile.type.startsWith("video/");
        if (selectedFile?.type.startsWith("image/")) {
            previewUrl = URL.createObjectURL(selectedFile);
            imagePreview.src = previewUrl;
            imagePreview.hidden = false;
        } else if (selectedFile?.type.startsWith("video/")) {
            previewUrl = URL.createObjectURL(selectedFile);
            videoPreview.src = previewUrl;
            videoPreview.hidden = false;
        }
        prompt.hidden = Boolean(selectedFile);
        fileName.hidden = !selectedFile;
        fileName.textContent = selectedFile?.name ?? "";
    };

    const clearDropError = () => {
        tdI18n.setText(dropError, "");
        dropError.hidden = true;
    };

    syncSelectedFile();
    // 파일 없이 누르면 제출 대신 파일 선택 창을 연다. JS가 없으면 required가 제출을 막는다.
    submit.addEventListener("click", event => {
        if (fileInput.files?.length) return;
        event.preventDefault();
        fileInput.click();
    });
    fileInput.addEventListener("change", () => {
        clearDropError();
        syncSelectedFile();
    });

    for (const eventName of ["dragenter", "dragover"]) {
        uploadZone.addEventListener(eventName, (event) => {
            event.preventDefault();
            uploadZone.classList.add("is-dragging");
        });
    }

    for (const eventName of ["dragleave", "drop"]) {
        uploadZone.addEventListener(eventName, (event) => {
            event.preventDefault();
            uploadZone.classList.remove("is-dragging");
        });
    }

    uploadZone.addEventListener("drop", (event) => {
        const droppedFiles = event.dataTransfer?.files;
        if (!droppedFiles?.length) {
            return;
        }

        if (droppedFiles.length > 1) {
            fileInput.value = "";
            syncSelectedFile();
            tdI18n.setText(dropError, "Upload.OneFile");
            dropError.hidden = false;
            return;
        }

        clearDropError();
        fileInput.files = droppedFiles;
        syncSelectedFile();
    });

    // htmx 4 uses Fetch; preserve real upload progress with an XHR transport
    // for this multipart form while keeping htmx redirects and lifecycle.
    form.addEventListener("htmx:config:request", event => {
        event.detail.ctx.request.timeout = 0;
    });
    function sendFile(url, options) {
        return new Promise((resolve, reject) => {
            const xhr = new XMLHttpRequest();
            const abort = () => xhr.abort();
            xhr.open(options.method, url);
            for (const [name, value] of Object.entries(options.headers)) xhr.setRequestHeader(name, value);
            xhr.upload.addEventListener("progress", event => {
                if (!event.lengthComputable) return;
                const percent = Math.min(100, Math.round(event.loaded / event.total * 100));
                progress.value = percent;
                tdI18n.setText(progressLabel, "Upload.Percent", [percent]);
            });
            xhr.onload = () => {
                const headers = new Headers();
                for (const line of xhr.getAllResponseHeaders().trim().split(/[\r\n]+/)) {
                    const colon = line.indexOf(":");
                    if (colon > 0) headers.append(line.slice(0, colon), line.slice(colon + 1).trim());
                }
                if (headers.get("HX-Redirect") === "/login") {
                    resolve(new Response(null, { status: 401 }));
                    return;
                }
                resolve(new Response(xhr.status === 204 ? null : xhr.responseText, { status: xhr.status, headers }));
            };
            xhr.onerror = () => reject(new TypeError("Upload failed"));
            xhr.onabort = () => reject(new DOMException("Upload aborted", "AbortError"));
            xhr.onloadend = () => options.signal.removeEventListener("abort", abort);
            options.signal.addEventListener("abort", abort, { once: true });
            if (options.signal.aborted) { reject(new DOMException("Upload aborted", "AbortError")); return; }
            xhr.send(options.body);
        });
    }
    form.addEventListener("htmx:before:request", event => {
        event.detail.ctx.fetch = async (url, options) => {
            // Check before XHR starts sending bytes. Keep this document (and its
            // FileList) alive if the owner needs to log in from another tab.
            const check = await fetch(url, {
                method: "HEAD", headers: { "HX-Request": "true" }, signal: options.signal, redirect: "error",
            });
            if (check.headers.get("HX-Redirect") === "/login") return new Response(null, { status: 401 });
            if (!check.ok) return check;
            const token = check.headers.get("X-CSRF-Token");
            if (check.status !== 204 || !token) throw new Error("Upload session check failed");
            options.body.set("__RequestVerificationToken", token);
            return sendFile(url, options);
        };
        login.hidden = true;
        uploadCard.classList.add("is-uploading");
        progressWrap.hidden = false;
        progress.value = 0;
        tdI18n.setText(progressLabel, "Upload.Percent", [0]);
        submit.disabled = true;
        document.getElementById("upload-progress-title").focus();
    });

    form.addEventListener("htmx:finally:request", (event) => {
        submit.disabled = false;

        if (!event.detail.ctx.response?.raw.ok) {
            const restoreFocus = document.activeElement === document.getElementById("upload-progress-title")
                || document.activeElement === document.body;
            uploadCard.classList.remove("is-uploading");
            const status = event.detail.ctx.response?.status;
            login.hidden = status !== 401;
            if (restoreFocus) (login.hidden ? submit : login).focus();
            tdI18n.setText(progressLabel, status === 401 ? "Upload.Expired"
                : status === 413 ? "Upload.TooLarge" : "Upload.Failed");
        }
    });
}

initializeUpload();
document.addEventListener("htmx:after:swap", event => {
    if (event.detail.ctx.target.id === "drop-pane") initializeUpload();
});
