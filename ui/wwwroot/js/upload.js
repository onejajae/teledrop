function initializeUpload() {
    const form = document.getElementById("upload-form");
    if (!form) return;
    const fileInput = document.getElementById("upload-file");
    const uploadZone = document.getElementById("upload-zone");
    const prompt = document.getElementById("upload-prompt");
    const fileMeta = document.getElementById("upload-meta");
    const fileName = document.getElementById("upload-filename");
    const fileSize = document.getElementById("upload-size");
    const dropError = document.getElementById("upload-drop-error");
    const progressWrap = document.getElementById("upload-progress-wrap");
    const progress = document.getElementById("upload-progress");
    const progressTitle = document.getElementById("upload-progress-title");
    const percentLabel = document.getElementById("upload-percent");
    const speed = document.getElementById("upload-speed");
    const uploadError = document.getElementById("upload-error");
    const login = document.getElementById("upload-login");
    const submit = document.getElementById("upload-submit");
    const submitLabel = submit.querySelector("span");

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
        login.hidden = true;
        uploadError.hidden = true;
        tdI18n.setText(uploadError, "");
        tdI18n.setText(submitLabel, "Upload");
        if (previewUrl) URL.revokeObjectURL(previewUrl);
        previewUrl = undefined;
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
        fileMeta.hidden = !selectedFile;
        fileName.textContent = selectedFile?.name ?? "";
        fileSize.textContent = selectedFile ? tdI18n.formatBytes(selectedFile.size) : "";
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
            if (!fileInput.disabled) uploadZone.classList.add("is-dragging");
        });
    }

    for (const eventName of ["dragleave", "drop"]) {
        uploadZone.addEventListener(eventName, (event) => {
            event.preventDefault();
            uploadZone.classList.remove("is-dragging");
        });
    }

    uploadZone.addEventListener("drop", (event) => {
        if (fileInput.disabled) return;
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
    function trackTransfer(xhr) {
        const upload = xhr.upload;
        const windowMs = 3000;
        const samples = [];
        let baseline = 0;
        let timer;
        upload.addEventListener("loadstart", () => {
            const started = performance.now();
            timer = setInterval(() => {
                const now = performance.now();
                // Use progress event times so delayed ticks don't extend the averaging window.
                while (samples.length && samples[0].time <= now - windowMs) baseline = samples.shift().bytes;
                const bytes = samples.length ? samples.at(-1).bytes - baseline : 0;
                const perSecond = bytes * 1000 / Math.min(windowMs, now - started);
                speed.textContent = tdI18n.formatBytes(perSecond, 1) + "/s";
                speed.hidden = false;
            }, 500);
        });
        upload.addEventListener("progress", event => {
            samples.push({ time: performance.now(), bytes: event.loaded });
            if (!event.lengthComputable || !event.total) return;
            const percent = Math.min(99, Math.floor(event.loaded / event.total * 100));
            if (progress.value === percent) return;
            progress.value = percent;
            tdI18n.setText(percentLabel, "Upload.Percent", [percent]);
        });
        upload.addEventListener("load", () => {
            progress.value = 100;
            tdI18n.setText(percentLabel, "Upload.Sent", [100]);
            tdI18n.setText(progressTitle, "Upload.Saving");
        });
        const stopSampling = () => {
            clearInterval(timer);
            speed.hidden = true;
        };
        upload.addEventListener("loadend", stopSampling);
        xhr.addEventListener("loadend", stopSampling);
    }
    function sendFile(url, options) {
        return new Promise((resolve, reject) => {
            const xhr = new XMLHttpRequest();
            const abort = () => xhr.abort();
            xhr.open(options.method, url);
            for (const [name, value] of Object.entries(options.headers)) xhr.setRequestHeader(name, value);
            trackTransfer(xhr);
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
        uploadError.hidden = true;
        uploadCard.classList.add("is-uploading");
        fileInput.disabled = true;
        progressWrap.hidden = false;
        progress.value = 0;
        tdI18n.setText(progressTitle, "Upload.Progress");
        tdI18n.setText(percentLabel, "Upload.Percent", [0]);
        submit.disabled = true;
        progressTitle.focus({ preventScroll: true });
    });

    form.addEventListener("htmx:finally:request", (event) => {
        const { response } = event.detail.ctx;
        if (!response?.raw.ok || !response.headers.get("HX-Redirect")) {
            const restoreFocus = document.activeElement === progressTitle
                || document.activeElement === document.body;
            uploadCard.classList.remove("is-uploading");
            fileInput.disabled = false;
            submit.disabled = false;
            progressWrap.hidden = true;
            const status = response?.status;
            login.hidden = status !== 401;
            uploadError.hidden = false;
            tdI18n.setText(uploadError, response?.raw.ok ? "Operation.Failed"
                : status === 401 ? "Upload.Expired"
                : status === 413 ? "Upload.TooLarge" : "Upload.Failed");
            tdI18n.setText(submitLabel, "Upload.Retry");
            if (restoreFocus) (login.hidden ? submit : login).focus();
        }
    });
}

initializeUpload();
document.addEventListener("htmx:after:swap", event => {
    if (event.detail.ctx.target.id === "drop-pane") initializeUpload();
});
