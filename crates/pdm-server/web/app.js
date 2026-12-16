/* Midnight PDM server web UI — vanilla JS SPA, no build step. */
"use strict";

const $ = (s) => document.querySelector(s);
const state = {
  token: localStorage.getItem("pdm_token") || null,
  user: JSON.parse(localStorage.getItem("pdm_user") || "null"),
  vaults: [],
};

async function api(path, opts = {}) {
  const headers = { "content-type": "application/json" };
  if (state.token) headers["authorization"] = "Bearer " + state.token;
  const r = await fetch(path, { ...opts, headers });
  if (r.status === 401) { logout(); throw new Error("session expired"); }
  const body = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(body.message || body.error || `HTTP ${r.status}`);
  return body;
}

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// ---------- auth ----------

$("#login-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("#login-error").textContent = "";
  const username = $("#login-user").value.trim();
  const body = { username };
  if ($("#login-token").value) body.token = $("#login-token").value;
  else if ($("#login-pass").value) body.password = $("#login-pass").value;
  else { $("#login-error").textContent = "enter a password or token"; return; }
  try {
    const r = await fetch("/api/v1/auth/login", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    const data = await r.json();
    if (!r.ok) throw new Error(data.message || data.error || "login failed");
    state.token = data.token || $("#login-token").value; // password login -> session token
    state.user = { username: data.username, role: data.role, user_id: data.user_id };
    localStorage.setItem("pdm_token", state.token);
    localStorage.setItem("pdm_user", JSON.stringify(state.user));
    showMain();
  } catch (err) {
    $("#login-error").textContent = err.message;
  }
});

function logout() {
  state.token = null; state.user = null;
  localStorage.removeItem("pdm_token");
  localStorage.removeItem("pdm_user");
  $("#main-view").classList.add("hidden");
  $("#login-view").classList.remove("hidden");
}
$("#logout").addEventListener("click", logout);

// ---------- tabs ----------

document.querySelectorAll(".tab").forEach((b) =>
  b.addEventListener("click", () => {
    document.querySelectorAll(".tab").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    document.querySelectorAll(".panel").forEach((p) => p.classList.add("hidden"));
    $("#tab-" + b.dataset.tab).classList.remove("hidden");
    if (b.dataset.tab === "users") loadUsers();
    if (b.dataset.tab === "locks") loadLocks();
    if (b.dataset.tab === "files") loadFiles();
  })
);

// ---------- vaults ----------

async function loadVaults() {
  state.vaults = await api("/api/v1/vaults");
  const tb = $("#vaults-table tbody");
  tb.innerHTML = "";
  for (const v of state.vaults) {
    const tr = document.createElement("tr");
    tr.innerHTML =
      `<td>${esc(v.name)}</td>` +
      `<td class="mono">${esc(v.id)}</td>` +
      `<td class="muted">—</td>` +
      `<td><button class="small" data-id="${esc(v.id)}" data-name="${esc(v.name)}">Client setup</button></td>`;
    tb.appendChild(tr);
  }
  tb.querySelectorAll("button").forEach((b) =>
    b.addEventListener("click", () => showVaultSetup(b.dataset.id, b.dataset.name))
  );
  populateVaultSelects();
  if (state.vaults.length) loadLocks();
}

function showVaultSetup(id, name) {
  const d = $("#vault-detail");
  d.classList.remove("hidden");
  d.innerHTML =
    `<h3>${esc(name)}</h3>` +
    `<p class="muted">Vault ID (source of truth — put this in each client's config):</p>` +
    `<pre>${esc(id)}</pre>` +
    `<p class="muted">Client config snippet:</p>` +
    `<pre>vault_id = "${esc(id)}"
vault_path = "/path/to/local/folder"   # where this vault lives on your PC
server_url = "https://your-server:8443"
token = "&lt;user-token-or-session&gt;"
username = "you"</pre>` +
    `<p class="muted small">The local folder is chosen per-workstation — the server never sees client paths.</p>`;
  d.scrollIntoView({ behavior: "smooth" });
}

$("#create-vault").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    await api("/api/v1/vaults", {
      method: "POST",
      body: JSON.stringify({ name: $("#new-vault-name").value.trim() }),
    });
    $("#new-vault-name").value = "";
    loadVaults();
  } catch (err) { alert(err.message); }
});

// ---------- vault file browser ----------

async function loadFiles() {
  const vault = $("#files-vault").value;
  if (!vault) { populateVaultSelects(); return; }
  const inc = $("#files-deleted").checked ? "&include_deleted=true" : "";
  try {
    const files = await api(`/api/v1/files?vault_id=${encodeURIComponent(vault)}${inc}`);
    const tb = $("#files-table tbody");
    tb.innerHTML = "";
    const sorted = [...files].sort((a, b) => a.rel_path.localeCompare(b.rel_path));
    for (const f of sorted) {
      const tr = document.createElement("tr");
      const upd = f.updated_at ? new Date(f.updated_at * 1000).toLocaleString() : "—";
      tr.innerHTML =
        `<td class="mono">${esc(f.rel_path)}</td>` +
        `<td>v${f.latest_version}</td>` +
        `<td class="muted">${upd}</td>` +
        `<td>${f.is_deleted ? '<span class="error">deleted</span>' : '<span class="muted">active</span>'}</td>`;
      tb.appendChild(tr);
    }
    $("#files-count").textContent = `${files.length} file${files.length === 1 ? "" : "s"}`;
  } catch (err) {
    $("#files-count").textContent = err.message;
  }
}

function populateVaultSelects() {
  for (const id of ["#locks-vault", "#files-vault"]) {
    const sel = $(id);
    const cur = sel.value;
    sel.innerHTML = state.vaults
      .map((v) => `<option value="${esc(v.id)}">${esc(v.name)}</option>`).join("");
    if (cur) sel.value = cur;
  }
}
$("#files-refresh").addEventListener("click", loadFiles);
$("#files-deleted").addEventListener("change", loadFiles);
$("#files-vault").addEventListener("change", loadFiles);

// ---------- users (admin) ----------

async function loadUsers() {
  try {
    const users = await api("/api/v1/admin/users");
    const tb = $("#users-table tbody");
    tb.innerHTML = "";
    for (const u of users) {
      const tr = document.createElement("tr");
      tr.innerHTML = `<td>${esc(u.username)}</td><td>${esc(u.role)}</td><td></td>`;
      tb.appendChild(tr);
    }
  } catch (err) { /* non-admin: hide panel */ document.querySelector('button.tab[data-tab="users"]').classList.add("hidden"); }
}

$("#create-user").addEventListener("submit", async (e) => {
  e.preventDefault();
  const box = $("#new-user-token");
  box.classList.add("hidden");
  try {
    const u = await api("/api/v1/admin/users", {
      method: "POST",
      body: JSON.stringify({
        username: $("#new-user-name").value.trim(),
        password: $("#new-user-pass").value,
        role: $("#new-user-role").value,
      }),
    });
    box.classList.remove("hidden");
    box.classList.add("token-box");
    box.innerHTML =
      `<strong>User created:</strong> ${esc(u.username)} (${esc(u.role)})<br>` +
      `<span class="muted">API token (shown once — give it to the user for daemon/CLI setup):</span><br>` +
      `<pre>${esc(u.token)}</pre>` +
      `<span class="muted small">They can also log in here with username + the password you set.</span>`;
    $("#new-user-name").value = ""; $("#new-user-pass").value = "";
    loadUsers();
  } catch (err) { alert(err.message); }
});

// ---------- locks ----------

async function loadLocks() {
  const vault = $("#locks-vault").value;
  if (!vault) return;
  try {
    const locks = await api(`/api/v1/locks?vault_id=${encodeURIComponent(vault)}`);
    const tb = $("#locks-table tbody");
    tb.innerHTML = "";
    for (const l of locks) {
      const tr = document.createElement("tr");
      const exp = l.expires_at ? new Date(l.expires_at * 1000).toLocaleString() : "—";
      tr.innerHTML =
        `<td class="mono">${esc(l.path)}</td><td>${esc(l.owner_user)}</td>` +
        `<td class="muted">${esc(l.owner_device)}</td><td>${exp}</td>` +
        `<td><button class="small danger" data-path="${esc(l.path)}">Force unlock</button></td>`;
      tb.appendChild(tr);
    }
    tb.querySelectorAll("button").forEach((b) =>
      b.addEventListener("click", async () => {
        if (!confirm(`Force-unlock "${b.dataset.path}"?`)) return;
        try {
          await api("/api/v1/locks/force", {
            method: "POST",
            body: JSON.stringify({ vault_id: vault, path: b.dataset.path, reason: "web ui force unlock" }),
          });
          loadLocks();
        } catch (err) { alert(err.message); }
      })
    );
  } catch (err) { /* member without admin: locks list may 403 — show message */ }
}
$("#locks-refresh").addEventListener("click", loadLocks);
$("#locks-vault").addEventListener("change", loadLocks);

// ---------- account ----------

$("#set-password").addEventListener("submit", async (e) => {
  e.preventDefault();
  const msg = $("#pw-msg");
  if ($("#new-pass").value !== $("#new-pass2").value) {
    msg.textContent = "passwords do not match"; msg.className = "error"; return;
  }
  try {
    await api("/api/v1/auth/set_password", {
      method: "POST",
      body: JSON.stringify({ password: $("#new-pass").value }),
    });
    msg.textContent = "password saved"; msg.className = "muted";
    $("#new-pass").value = $("#new-pass2").value = "";
  } catch (err) { msg.textContent = err.message; msg.className = "error"; }
});

// ---------- boot ----------

function showMain() {
  $("#login-view").classList.add("hidden");
  $("#main-view").classList.remove("hidden");
  $("#who").textContent = `${state.user.username} · ${state.user.role}`;
  $("#acct-user").textContent = state.user.username;
  $("#acct-role").textContent = state.user.role;
  document.querySelector('button.tab[data-tab="users"]').classList.toggle("hidden", state.user.role !== "admin");
  $("#create-vault").classList.toggle("hidden", state.user.role !== "admin");
  loadVaults();
}

if (state.token) {
  // validate stored token
  api("/api/v1/vaults").then(showMain).catch(() => {});
}
