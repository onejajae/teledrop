(() => {
    let generation = 0;
    let loading = false;
    const requests = new WeakMap();
    const root = () => document.getElementById("drop-list");
    const fields = ["search", "sort", "direction", "pageNumber"];
    const selected = () => document.querySelector("#drop-pane [data-drop-slug]")?.dataset.dropSlug || "";
    const readState = () => JSON.parse(root()?.dataset.listState || "{}");
    let desired = readState();

    document.addEventListener("htmx:config:request", event => {
        const { ctx } = event.detail;
        const detail = ctx.request;
        const list = ctx.sourceElement.closest?.("#drop-list");
        if (!list) return;
        const values = new URL(detail.action, document.baseURI).searchParams;
        // Only the list itself initiates automatic refreshes.
        if (ctx.sourceElement !== list) {
            // Capture the requested state before its response can replace the list.
            const next = { ...readState(), pageNumber: 1 };
            for (const name of fields) {
                if (values.has(name)) next[name] = values.get(name);
                if (detail.body.has(name)) next[name] = detail.body.get(name);
            }
            desired = next;
        }
        detail.action = new URL(list.dataset.listUrl, document.baseURI).pathname;
        detail.body.set("handler", "DropList");
        detail.body.set("currentSlug", selected());
        for (const name of fields) detail.body.set(name, desired[name] ?? "");
    });

    document.addEventListener("htmx:before:request", event => {
        if (!event.detail.ctx.sourceElement.closest?.("#drop-list")) return;
        requests.set(event.detail.ctx, { generation: ++generation });
        loading = true;
        const status = document.getElementById("drop-list-status");
        tdI18n.setText(status, "List.Loading");
    });
    document.addEventListener("htmx:before:swap", event => {
        const request = requests.get(event.detail.ctx);
        if (request && request.generation !== generation) {
            event.preventDefault();
            return;
        }
        if (request && root()?.contains(document.activeElement)) {
            request.focus = document.activeElement;
            request.focusId = document.activeElement.id;
        }
    });
    document.addEventListener("htmx:after:swap", event => {
        const { ctx } = event.detail;
        if (ctx.target.id !== "drop-pane" && !requests.has(ctx)) return;
        // A list request can finish after the user has opened a different file.
        const list = root();
        const slug = selected();
        for (const row of list.querySelectorAll("[data-drop-slug]")) {
            const current = row.dataset.dropSlug === slug;
            row.classList.toggle("is-current", current);
            if (current) row.setAttribute("aria-current", "page");
            else row.removeAttribute("aria-current");
        }
        for (const link of list.querySelectorAll("a[hx-get]")) link.pathname = location.pathname;
        const form = list.querySelector("form");
        if (form) form.action = location.pathname;
    });
    document.addEventListener("htmx:finally:request", event => {
        const request = requests.get(event.detail.ctx);
        if (!request || request.generation !== generation) return;
        loading = false;
        const successful = event.detail.ctx.response?.raw.ok && !event.detail.ctx.status.startsWith("error");
        const error = root()?.querySelector("[data-list-error]");
        if (error) error.hidden = successful;
        if (successful) {
            desired = readState();
            if (request.focus && !request.focus.isConnected && document.activeElement === document.body) {
                const target = document.getElementById(request.focusId);
                if (target?.getClientRects().length) target.focus();
                if (document.activeElement === document.body) {
                    const fallback = request.focusId.startsWith("drop-search-") ? "drop-search-toggle" : "drop-list-heading";
                    document.getElementById(fallback)?.focus();
                }
            }
        }
        const status = document.getElementById("drop-list-status");
        tdI18n.setText(status, successful ? root().getAttribute("data-i18n-summary") : "",
            JSON.parse(root()?.getAttribute("data-i18n-args") || "[]"));
    });
    document.addEventListener("drop-change-started", () => { generation++; });
    document.addEventListener("drop-change-finished", event => {
        // An invalidated search still needs a result even if the write failed.
        if (!event.detail.changed && !loading) return;
        const list = root();
        if (!list) return;
        htmx.ajax("GET", list.dataset.listUrl, {
            source: list, target: list, swap: "outerHTML",
        }).catch(() => {});
    });
})();
