(() => {
    const pane = document.getElementById("drop-pane");
    if (!pane || !window.htmx) return;
    const error = document.getElementById("drop-navigation-error");
    const busy = () => pane.querySelector("#drop-detail[aria-busy=true], .is-uploading");
    const listTop = () => document.getElementById("drop-list").getBoundingClientRect().top;
    let pending;
    let index = history.state?.fileIndex ?? 0;
    history.scrollRestoration = "manual";
    history.replaceState({ fileIndex: index, y: scrollY }, "");

    function report(key) {
        tdI18n.setText(error, key);
        error.hidden = false;
    }

    function visit(path, restore) {
        if (busy()) {
            // A save must finish against its original file. Never queue a form.
            if (restore) history.go(index - restore.fileIndex);
            report("Navigation.Wait");
            return;
        }
        error.hidden = true;
        pane.inert = true;
        pane.setAttribute("aria-busy", "true");
        pending = { path, restore };
        htmx.ajax("GET", path, {
            source: pane, target: pane, swap: "innerHTML settle:0", visit: pending,
        });
    }

    document.addEventListener("click", event => {
        const link = event.target.closest("a[data-pane-link]");
        if (!link || event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey
            || event.altKey || event.shiftKey || link.target || link.origin !== location.origin) return;
        event.preventDefault();
        if (pending?.restore || pending?.path === link.pathname) return;
        if (link.pathname === location.pathname && !pending) return;
        visit(link.pathname);
    });
    window.addEventListener("popstate", event => {
        if (event.state?.fileIndex === undefined || (event.state.fileIndex === index && !pending)) return;
        visit(location.pathname, event.state);
    });

    pane.addEventListener("htmx:after:request", event => {
        const { visit } = event.detail.ctx;
        if (visit && visit !== pending) event.preventDefault();
    });
    pane.addEventListener("htmx:before:swap", event => {
        const { ctx, tasks } = event.detail;
        if (!ctx.visit) return;
        if (ctx.visit !== pending || !ctx.response.raw.ok ||
            !tasks[0]?.fragment.querySelector("#upload-card, #drop-detail, #public-drop[data-drop-slug]")) {
            event.preventDefault();
            return;
        }
        // Anchor the list if the user has scrolled down to it. File previews differ in height.
        pending.top = listTop();
        pending.y = scrollY;
        for (const media of pane.querySelectorAll("audio, video")) media.pause();
    });
    pane.addEventListener("htmx:after:swap", event => {
        const { visit } = event.detail.ctx;
        if (!visit || visit !== pending) return;
        const { path, restore, top, y } = visit;
        if (restore) {
            index = restore.fileIndex;
            scrollTo(0, restore.y);
        } else {
            history.replaceState({ fileIndex: index, y }, "");
            if (y > 0) scrollBy(0, listTop() - top);
            history.pushState({ fileIndex: ++index, y: scrollY }, "", path);
        }
        document.querySelector("#language-form [name=returnUrl]").value = location.pathname + location.search;
        const heading = pane.querySelector("h1");
        tdI18n.setPageTitle(heading, heading.closest("#upload-card") ? "Home" : "");
        pane.inert = false;
        if (document.activeElement === document.body || document.activeElement.matches("[data-pane-link]")) {
            heading.focus({ preventScroll: true });
        }
        visit.done = true;
    });
    pane.addEventListener("htmx:finally:request", event => {
        const { ctx } = event.detail;
        if (!ctx.visit || ctx.visit !== pending) return;
        pending = null;
        pane.inert = false;
        pane.removeAttribute("aria-busy");
        if (ctx.visit.done || ctx.response?.headers.has("HX-Redirect")) return;
        // A failed history request has already changed the address. Return to
        // the open file without destroying its editor or replaying a write.
        if (ctx.visit.restore) {
            if (ctx.response?.status === 401 || ctx.response?.raw.ok) {
                // The share can still be visited as a guest after owner expiry.
                location.reload();
                return;
            }
            const distance = index - ctx.visit.restore.fileIndex;
            if (distance) history.go(distance);
        }
        report(ctx.response?.status === 404 ? "Operation.NotFound" : "Request.Failed");
    });
})();
