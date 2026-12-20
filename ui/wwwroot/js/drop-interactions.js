(() => {
    let detail = document.getElementById("drop-detail");
    const active = new Set();
    const uncertain = new Set();
    const dialogs = { access: "password-dialog", slug: "url-dialog", delete: "delete-dialog" };
    const navigates = group => group === "slug" || group === "delete";
    let checking = false;
    let changed = false;
    let desiredFavorite = null;
    let leaving = false;

    function message(group, key = "") {
        for (const node of document.querySelectorAll(`[data-operation-error="${group}"]`)) {
            tdI18n.setText(node, key);
            node.hidden = !key;
        }
    }

    function showFavorite(value) {
        const button = document.getElementById("favorite-button");
        tdI18n.setText(button.querySelector("[data-favorite-label]"), value ? "Favorite.Clear" : "Favorite.Set");
        button.querySelector("[data-favorite-filled]").hidden = !value;
        button.querySelector("[data-favorite-empty]").hidden = value;
        document.querySelector("#drop-favorite [name=IsFavorite]").value = String(!value);
        for (const row of document.querySelectorAll("#drop-list [data-drop-slug]")) {
            if (row.dataset.dropSlug === detail.dataset.dropSlug) {
                row.querySelector("[data-list-favorite]").hidden = !value;
            }
        }
    }

    function locked(group) {
        return leaving || uncertain.size > 0 || active.has("delete") || active.has("slug") || active.has(group);
    }

    // Keep the dialog editable while another save finishes. Only a new, explicit
    // submit may send a rename or deletion. Never keep a form to submit later.
    function updateControls() {
        if (!detail) return;
        detail.setAttribute("aria-busy", String(active.size > 0 || checking || leaving));
        for (const form of document.querySelectorAll("form[data-drop-action]")) {
            const group = form.dataset.dropAction;
            const busy = locked(group);
            const wait = navigates(group) && active.size > 0 && !busy;
            form.setAttribute("aria-busy", String(active.has(group)));
            for (const input of form.querySelectorAll("input:not([type=hidden]), textarea")) input.disabled = busy;
            for (const button of form.querySelectorAll("button[type=submit]")) button.disabled = busy || wait;
            if (navigates(group)) {
                const dialog = form.closest("dialog");
                dialog.querySelector("[data-wait-for-save]").hidden = !wait;
                for (const button of dialog.querySelectorAll("[data-dialog-close]")) button.disabled = active.has(group);
            }
        }
        document.getElementById("access-toggle").disabled = locked("access");
        document.querySelector("[data-favorite-retry]").disabled = locked("favorite");
        document.querySelector("[data-favorite-recheck]").disabled = checking || active.size > 0;
    }

    document.addEventListener("submit", event => {
        const group = event.target.dataset.dropAction;
        if (!group || !window.htmx) return;
        if (locked(group) || (navigates(group) && (active.size || !event.target.closest("dialog").open))) {
            event.preventDefault();
            event.stopImmediatePropagation();
        }
    }, true);

    function finishListUpdate() {
        document.dispatchEvent(new CustomEvent("drop-change-finished", { detail: { changed } }));
        changed = false;
    }

    function finishChanges() {
        updateControls();
        if (active.size || leaving) return;
        if (uncertain.size) checkResult();
        else finishListUpdate();
    }

    // A lost response may have committed. Read the original ID once after all
    // writes finish, even if more than one action needs reconciliation.
    function checkResult() {
        if (checking || active.size || !uncertain.size) return;
        checking = true;
        for (const group of uncertain) message(group, "Operation.Checking");
        updateControls();
        htmx.ajax("GET", detail.dataset.recoveryStateUrl, {
            source: detail, target: detail, swap: "none",
        }).catch(() => {}); // The request lifecycle handles both HTTP and network failures.
    }

    function recovered(ctx, successful) {
        checking = false;
        const exists = ctx.response?.headers.get("X-Drop-Exists");
        const destination = ctx.response?.headers.get("X-Drop-Location");
        if (!successful || !destination || !["true", "false"].includes(exists)) {
            for (const group of uncertain) message(group, "Operation.CheckFailed");
            if (uncertain.has("favorite")) document.getElementById("favorite-recovery").hidden = false;
            updateControls();
            finishListUpdate();
            return;
        }
        if (exists === "false" || new URL(destination, document.baseURI).pathname !== location.pathname) {
            leaving = true;
            location.assign(destination);
            return;
        }
        // Recovery replaces the menu, not an open password dialog or its draft.
        const title = document.getElementById("drop-access").dataset.accessLevel === "password"
            ? "Password.Change" : "Password.Publish";
        tdI18n.setText(document.getElementById("password-title"), title);
        tdI18n.setText(document.querySelector("#password-form button[type=submit]"), title);
        for (const group of uncertain) {
            if (group === "favorite") {
                const actual = document.getElementById("drop-favorite").dataset.favoriteValue === "true";
                showFavorite(actual);
                const matches = actual === desiredFavorite;
                message(group, matches ? "" : "Favorite.Uncertain");
                document.getElementById("favorite-recovery").hidden = matches;
                if (matches) desiredFavorite = null;
            } else {
                message(group, "Operation.Uncertain");
            }
        }
        uncertain.clear();
        changed = true;
        finishChanges();
    }

    document.addEventListener("htmx:before:request", event => {
        const { sourceElement: form } = event.detail.ctx;
        const group = form.dataset?.dropAction;
        if (!group) return;
        active.add(group);
        document.dispatchEvent(new Event("drop-change-started"));
        message(group);
        if (group === "favorite") {
            desiredFavorite = form.elements.IsFavorite.value === "true";
            document.getElementById("favorite-recovery").hidden = true;
            showFavorite(desiredFavorite);
        }
        updateControls();
    });

    document.addEventListener("htmx:before:swap", event => {
        const { ctx } = event.detail;
        const unlock = ctx.sourceElement.matches?.("[data-public-unlock]");
        if (unlock) ctx.restoreUnlockFocus = Boolean(document.activeElement.closest?.("[data-public-unlock]"));
        // Only the unlock form uses 401 HTML for inline validation.
        if (ctx.response.status >= 400 && !(unlock && ctx.response.status === 401
                && ctx.response.headers.get("Content-Type")?.includes("text/html"))) {
            event.preventDefault();
        }
    });

    document.addEventListener("htmx:finally:request", event => {
        const { ctx } = event.detail;
        const successful = ctx.response?.raw.ok && !ctx.status.startsWith("error");
        if (ctx.response?.headers.get("HX-Redirect")) { leaving = true; return; }
        if (detail && ctx.sourceElement === detail) {
            recovered(ctx, successful);
            return;
        }
        if (!(ctx.sourceElement instanceof HTMLFormElement)) return;
        const group = ctx.sourceElement.dataset.dropAction;
        if (!group) {
            if (ctx.sourceElement.matches("[data-public-unlock]") && !successful && ctx.response?.status !== 401) {
                const error = document.querySelector("[data-public-error]");
                if (error) { tdI18n.setText(error, "Request.Failed"); error.hidden = false; }
            }
            return;
        }
        active.delete(group);
        const outcome = ctx.response?.headers.get("X-Drop-Outcome");
        if (successful && outcome === "changed") {
            changed = true;
            if (group === "favorite") desiredFavorite = null;
            document.getElementById(dialogs[group])?.close();
        } else if (outcome !== "invalid") {
            if (group === "metadata") {
                message(group, ctx.response?.status === 404 ? "Operation.NotFound" : "Operation.Failed");
            } else {
                uncertain.add(group);
            }
        }
        finishChanges();
        if (successful && outcome === "changed" && !document.querySelector("dialog:modal")
            && document.activeElement === document.body) {
            document.getElementById(group === "access" ? "access-toggle" : "drop-actions-toggle")?.focus();
        }
    });

    // 설명은 ⋯ 메뉴에서 열어 그 자리에서 고친다. 저장 요청은 다른 드롭 작업과 같은 metadata 흐름을 탄다.
    const fitDescription = input => { input.style.height = "auto"; input.style.height = `${input.scrollHeight + 2}px`; };
    function openDescription(editor) {
        const input = editor.querySelector("[data-description-input]");
        if (editor.classList.contains("is-editing")) { input.focus(); return; }
        input.dataset.original = input.value;
        editor.classList.add("is-editing");
        fitDescription(input);
        input.focus();
        input.setSelectionRange(input.value.length, input.value.length);
    }
    function closeDescription(editor) {
        if (active.has("metadata")) return;
        const input = editor.querySelector("[data-description-input]");
        input.value = input.dataset.original ?? input.value;
        editor.classList.remove("is-editing");
        message("metadata");
        document.getElementById("drop-actions-toggle")?.focus();
    }
    document.addEventListener("click", event => {
        const editor = document.getElementById("drop-description-editor");
        if (!editor) return;
        if (event.target.closest?.("[data-description-edit]")) openDescription(editor);
        else if (event.target.closest?.("#drop-description-editor [data-description-cancel]")) closeDescription(editor);
    });
    document.addEventListener("keydown", event => {
        const input = event.target.closest?.("[data-description-input]");
        if (!input) return;
        if (event.key === "Escape") { event.preventDefault(); closeDescription(input.closest("#drop-description-editor")); }
        else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) { event.preventDefault(); input.form.requestSubmit(); }
    });
    document.addEventListener("input", event => {
        if (event.target.matches?.("[data-description-input]")) fitDescription(event.target);
    });

    document.addEventListener("click", async event => {
        if (event.target.closest("#drop-list-refresh") && uncertain.size) checkResult();
        if (event.target.closest("#copy-share-link")) {
            const button = document.getElementById("copy-share-link");
            const input = document.getElementById("share-link");
            try { await navigator.clipboard.writeText(input.value); tdI18n.setText(button, "Copy.Done"); }
            catch { input.select(); tdI18n.setText(button, "Copy.Selected"); }
        }
        if (event.target.closest("[data-favorite-recheck]")) {
            uncertain.add("favorite");
            checkResult();
        }
        if (event.target.closest("[data-favorite-retry]") && desiredFavorite !== null) {
            const form = document.getElementById("drop-favorite");
            form.elements.IsFavorite.value = String(desiredFavorite);
            form.requestSubmit();
        }
    });
    document.addEventListener("input", event => {
        if (!event.target.matches("#NewDropPassword, [data-password-confirm]")) return;
        const password = document.getElementById("NewDropPassword");
        const confirmation = document.querySelector("[data-password-confirm]");
        tdI18n.setValidity(confirmation, password.value === confirmation?.value ? "" : "Password.Mismatch");
    });
    document.addEventListener("htmx:after:swap", event => {
        if (event.detail.ctx.target.id === "drop-pane") {
            detail = document.getElementById("drop-detail");
            uncertain.clear();
            desiredFavorite = null;
        }
        updateControls();
        if (active.has("favorite")) showFavorite(desiredFavorite);
        const publicHeading = document.getElementById("public-drop-heading");
        if (publicHeading && event.detail.ctx.sourceElement.matches?.("[data-public-unlock]")) tdI18n.setPageTitle(publicHeading);
        if (event.detail.ctx.restoreUnlockFocus && document.activeElement === document.body) {
            (document.getElementById("DropPassword") || document.getElementById("public-drop-heading"))?.focus();
        }
    });
    updateControls();
})();
