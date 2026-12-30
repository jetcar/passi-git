<script setup lang="ts">
import { onMounted, ref, watch } from 'vue';
import {
  api,
  type BlobContent,
  type CommitDetail,
  type CommitSummary,
  type MeResponse,
  type RefInfo,
  type RepoDetail,
  type TreeEntry,
  type Visibility,
} from '../api';

const props = defineProps<{
  owner: string;
  name: string;
  me: MeResponse | null;
}>();

const emit = defineEmits<{
  (e: 'back'): void;
  (e: 'deleted'): void;
}>();

const tab = ref<'code' | 'commits' | 'settings'>('code');
const repo = ref<RepoDetail | null>(null);
const refs = ref<RefInfo[]>([]);
const currentRef = ref('');
const currentPath = ref('');
const entries = ref<TreeEntry[]>([]);
const readme = ref<BlobContent | null>(null);
const selectedBlob = ref<BlobContent | null>(null);
const commits = ref<CommitSummary[]>([]);
const selectedCommit = ref<CommitDetail | null>(null);

const loading = ref(true);
const actionBusy = ref(false);
const error = ref<string | null>(null);
const notice = ref<string | null>(null);
const copied = ref(false);

// Settings form
const editDesc = ref('');
const editVis = ref<Visibility>('private');
const editMirrorEnabled = ref(true);
const editMirrorInterval = ref(3600);
const confirmPromote = ref(false);

async function loadAll() {
  loading.value = true;
  error.value = null;
  try {
    const detail = await api.getRepo(props.owner, props.name);
    repo.value = detail;
    editDesc.value = detail.description;
    editVis.value = detail.visibility;
    editMirrorEnabled.value = detail.mirror_enabled;
    editMirrorInterval.value = detail.mirror_interval_secs;

    refs.value = await api.getRefs(props.owner, props.name);
    currentRef.value =
      refs.value.find((r) => r.kind === 'branch' && r.name === detail.default_branch)?.name ||
      refs.value.find((r) => r.kind === 'branch')?.name ||
      detail.default_branch;

    await loadTree('');
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    loading.value = false;
  }
}

async function loadTree(path: string) {
  currentPath.value = path;
  selectedBlob.value = null;
  try {
    const res = await api.getTree(props.owner, props.name, currentRef.value, path);
    entries.value = res.entries;
    readme.value = res.readme;
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  }
}

async function openEntry(entry: TreeEntry) {
  if (entry.kind === 'tree') {
    await loadTree(entry.path);
  } else if (entry.kind === 'blob') {
    try {
      selectedBlob.value = await api.getBlob(props.owner, props.name, currentRef.value, entry.path);
    } catch (e) {
      error.value = e instanceof Error ? e.message : String(e);
    }
  }
}

async function loadCommits() {
  selectedCommit.value = null;
  try {
    commits.value = await api.getCommits(props.owner, props.name, currentRef.value, 50, 0);
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  }
}

async function openCommit(sha: string) {
  try {
    selectedCommit.value = await api.getCommit(props.owner, props.name, sha);
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  }
}

async function copyCloneUrl() {
  if (!repo.value) return;
  await navigator.clipboard.writeText(repo.value.clone_url);
  copied.value = true;
  setTimeout(() => (copied.value = false), 2000);
}

async function handleSync() {
  actionBusy.value = true;
  error.value = null;
  notice.value = null;
  try {
    await api.syncRepo(props.owner, props.name);
    notice.value = 'Mirror synced from GitHub.';
    await loadAll();
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    actionBusy.value = false;
  }
}

async function handlePromote() {
  actionBusy.value = true;
  error.value = null;
  notice.value = null;
  try {
    await api.promoteRepo(props.owner, props.name);
    confirmPromote.value = false;
    notice.value = 'Repository promoted to Native mode! You can now git push directly to this server.';
    await loadAll();
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    actionBusy.value = false;
  }
}

async function handleSaveSettings() {
  actionBusy.value = true;
  error.value = null;
  notice.value = null;
  try {
    await api.updateRepo(props.owner, props.name, {
      description: editDesc.value,
      visibility: editVis.value,
      mirror_enabled: editMirrorEnabled.value,
      mirror_interval_secs: editMirrorInterval.value,
    });
    notice.value = 'Settings saved.';
    await loadAll();
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    actionBusy.value = false;
  }
}

async function handleDelete() {
  if (!window.confirm(`Permanently delete ${props.owner}/${props.name}? This cannot be undone.`)) {
    return;
  }
  actionBusy.value = true;
  try {
    await api.deleteRepo(props.owner, props.name);
    emit('deleted');
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    actionBusy.value = false;
  }
}

function parentPath(p: string): string {
  const parts = p.split('/').filter(Boolean);
  parts.pop();
  return parts.join('/');
}

watch(tab, (t) => {
  if (t === 'commits') loadCommits();
});

watch(currentRef, () => {
  if (tab.value === 'code') loadTree('');
  if (tab.value === 'commits') loadCommits();
});

onMounted(loadAll);
</script>

<template>
  <div>
    <button class="btn btn-link btn-sm ps-0 mb-2 text-decoration-none" @click="emit('back')">
      <i class="bi bi-arrow-left me-1"></i>Back to Repositories
    </button>

    <div v-if="error" class="alert alert-danger">{{ error }}</div>
    <div v-if="notice" class="alert alert-success">{{ notice }}</div>
    <div v-if="loading" class="text-center py-5 text-secondary">Loading repository...</div>

    <template v-else-if="repo">
      <div class="d-flex flex-wrap justify-content-between align-items-start gap-3 mb-3">
        <div>
          <h3 class="mb-1 d-flex align-items-center gap-2 flex-wrap">
            <span>{{ repo.owner }} / {{ repo.name }}</span>
            <span class="badge fs-6" :class="repo.visibility === 'public' ? 'text-bg-success' : 'text-bg-warning'">
              {{ repo.visibility }}
            </span>
            <span class="badge fs-6" :class="repo.mode === 'mirror' ? 'text-bg-info' : 'text-bg-secondary'">
              {{ repo.mode === 'mirror' ? 'GitHub Mirror (read-only)' : 'Native' }}
            </span>
          </h3>
          <p v-if="repo.description" class="text-secondary mb-1">{{ repo.description }}</p>
          <div v-if="repo.mirror_url" class="small text-secondary">
            Upstream: <code>{{ repo.mirror_url }}</code>
          </div>
        </div>

        <div class="d-flex flex-wrap gap-2">
          <button
            v-if="repo.can_manage && repo.mode === 'mirror'"
            class="btn btn-outline-info btn-sm"
            :disabled="actionBusy"
            @click="handleSync"
          >
            <i class="bi bi-arrow-repeat me-1"></i>Sync Now
          </button>
          <button
            v-if="repo.can_manage && repo.mode === 'mirror'"
            class="btn btn-warning btn-sm"
            :disabled="actionBusy"
            @click="confirmPromote = true"
          >
            <i class="bi bi-rocket-takeoff me-1"></i>Promote to Native
          </button>
        </div>
      </div>

      <div v-if="confirmPromote" class="alert alert-warning d-flex flex-wrap justify-content-between align-items-center gap-2">
        <div>
          <strong>Promote to Native repository?</strong>
          This detaches the GitHub pull-mirror and unlocks direct <code>git push</code> to Passi Git.
        </div>
        <div class="d-flex gap-2">
          <button class="btn btn-warning btn-sm" :disabled="actionBusy" @click="handlePromote">Confirm Promote</button>
          <button class="btn btn-outline-secondary btn-sm" @click="confirmPromote = false">Cancel</button>
        </div>
      </div>

      <div class="input-group input-group-sm mb-3" style="max-width: 600px">
        <span class="input-group-text">HTTPS Clone</span>
        <input class="form-control font-monospace" :value="repo.clone_url" readonly />
        <button class="btn btn-outline-secondary" @click="copyCloneUrl">
          <i class="bi" :class="copied ? 'bi-check-lg text-success' : 'bi-clipboard'"></i>
        </button>
      </div>

      <ul class="nav nav-tabs mb-3">
        <li class="nav-item">
          <button class="nav-link" :class="{ active: tab === 'code' }" @click="tab = 'code'">
            <i class="bi bi-code-slash me-1"></i>Code
          </button>
        </li>
        <li class="nav-item">
          <button class="nav-link" :class="{ active: tab === 'commits' }" @click="tab = 'commits'">
            <i class="bi bi-clock-history me-1"></i>Commits
          </button>
        </li>
        <li v-if="repo.can_manage" class="nav-item">
          <button class="nav-link" :class="{ active: tab === 'settings' }" @click="tab = 'settings'">
            <i class="bi bi-gear me-1"></i>Settings
          </button>
        </li>
      </ul>

      <!-- CODE TAB -->
      <div v-if="tab === 'code'">
        <div class="d-flex align-items-center gap-2 mb-3 flex-wrap">
          <select v-model="currentRef" class="form-select form-select-sm" style="max-width: 240px">
            <option v-for="r in refs" :key="r.full_name" :value="r.name">
              {{ r.kind === 'tag' ? 'tag: ' : '' }}{{ r.name }}
            </option>
            <option v-if="refs.length === 0" :value="repo.default_branch">{{ repo.default_branch }}</option>
          </select>

          <span v-if="currentPath" class="small text-secondary font-monospace">/{{ currentPath }}</span>
        </div>

        <div v-if="selectedBlob" class="card mb-3">
          <div class="card-header d-flex justify-content-between align-items-center">
            <span class="font-monospace small">{{ selectedBlob.path }} ({{ selectedBlob.size }} bytes)</span>
            <button class="btn btn-sm btn-outline-secondary" @click="selectedBlob = null">Back to Tree</button>
          </div>
          <div class="card-body p-0">
            <div v-if="selectedBlob.is_binary" class="p-4 text-secondary">Binary file ({{ selectedBlob.size }} bytes).</div>
            <pre v-else class="p-3 mb-0 small overflow-auto" style="max-height: 70vh"><code>{{ selectedBlob.content }}</code></pre>
          </div>
        </div>

        <div v-else class="card mb-3">
          <div v-if="entries.length === 0" class="card-body text-secondary text-center py-4">
            Empty repository (no commits yet).
          </div>
          <div v-else class="list-group list-group-flush">
            <button
              v-if="currentPath"
              class="list-group-item list-group-item-action font-monospace small"
              @click="loadTree(parentPath(currentPath))"
            >
              <i class="bi bi-arrow-90deg-up me-2"></i>..
            </button>
            <button
              v-for="entry in entries"
              :key="entry.path"
              class="list-group-item list-group-item-action d-flex justify-content-between align-items-center py-2"
              @click="openEntry(entry)"
            >
              <span class="font-monospace small">
                <i
                  class="bi me-2"
                  :class="entry.kind === 'tree' ? 'bi-folder-fill text-warning' : 'bi-file-earmark-code text-secondary'"
                ></i>
                {{ entry.name }}
              </span>
              <span v-if="entry.size !== null" class="small text-secondary">{{ entry.size }} B</span>
            </button>
          </div>
        </div>

        <div v-if="readme && !selectedBlob && !readme.is_binary" class="card">
          <div class="card-header small fw-semibold">{{ readme.path }}</div>
          <pre class="card-body mb-0 small overflow-auto" style="white-space: pre-wrap">{{ readme.content }}</pre>
        </div>
      </div>

      <!-- COMMITS TAB -->
      <div v-else-if="tab === 'commits'">
        <div v-if="selectedCommit" class="card">
          <div class="card-header d-flex justify-content-between align-items-center">
            <div>
              <div class="fw-semibold">{{ selectedCommit.subject }}</div>
              <div class="small text-secondary">
                {{ selectedCommit.author_name }} · <code>{{ selectedCommit.oid }}</code> · {{ new Date(selectedCommit.authored_at).toLocaleString() }}
              </div>
            </div>
            <button class="btn btn-sm btn-outline-secondary" @click="selectedCommit = null">Back to Commits</button>
          </div>
          <div class="card-body">
            <pre v-if="selectedCommit.body" class="small text-secondary mb-3">{{ selectedCommit.body }}</pre>
            <pre class="small bg-body-tertiary p-3 rounded overflow-auto mb-0" style="max-height: 70vh"><code>{{ selectedCommit.diff }}</code></pre>
          </div>
        </div>

        <div v-else class="list-group">
          <div v-if="commits.length === 0" class="list-group-item text-secondary text-center py-4">No commits found.</div>
          <button
            v-for="c in commits"
            :key="c.oid"
            class="list-group-item list-group-item-action d-flex justify-content-between align-items-center gap-2"
            @click="openCommit(c.oid)"
          >
            <div>
              <div class="fw-semibold">{{ c.subject }}</div>
              <div class="small text-secondary">{{ c.author_name }} · {{ new Date(c.authored_at).toLocaleString() }}</div>
            </div>
            <code class="badge text-bg-secondary">{{ c.short_oid }}</code>
          </button>
        </div>
      </div>

      <!-- SETTINGS TAB -->
      <div v-else-if="tab === 'settings' && repo.can_manage" class="row g-4">
        <div class="col-lg-7">
          <div class="card">
            <div class="card-header fw-semibold">Repository Settings</div>
            <form class="card-body" @submit.prevent="handleSaveSettings">
              <div class="mb-3">
                <label class="form-label small">Description</label>
                <input v-model="editDesc" class="form-control form-control-sm" />
              </div>
              <div class="mb-3">
                <label class="form-label small">Visibility</label>
                <select v-model="editVis" class="form-select form-select-sm">
                  <option value="private">Private</option>
                  <option value="public">Public</option>
                </select>
              </div>
              <template v-if="repo.mode === 'mirror'">
                <div class="form-check form-switch mb-3">
                  <input id="mirrorEn" v-model="editMirrorEnabled" class="form-check-input" type="checkbox" />
                  <label class="form-check-label small" for="mirrorEn">Enable automatic pull-mirror sync</label>
                </div>
                <div class="mb-3">
                  <label class="form-label small">Sync Interval (seconds)</label>
                  <input v-model.number="editMirrorInterval" type="number" min="60" class="form-control form-control-sm" />
                </div>
              </template>
              <button type="submit" class="btn btn-primary btn-sm" :disabled="actionBusy">Save Changes</button>
            </form>
          </div>
        </div>

        <div class="col-lg-5 d-flex flex-column gap-3">
          <div v-if="repo.sync_logs.length > 0" class="card">
            <div class="card-header fw-semibold">Recent Mirror Sync Logs</div>
            <ul class="list-group list-group-flush small">
              <li v-for="log in repo.sync_logs" :key="log.id" class="list-group-item">
                <span class="badge me-2" :class="log.status === 'ok' ? 'text-bg-success' : 'text-bg-danger'">{{ log.status }}</span>
                <span class="text-secondary">{{ new Date(log.started_at).toLocaleString() }}</span>
                <div v-if="log.message" class="text-secondary mt-1">{{ log.message }}</div>
              </li>
            </ul>
          </div>

          <div class="card border-danger">
            <div class="card-header text-danger fw-semibold">Danger Zone</div>
            <div class="card-body">
              <button class="btn btn-outline-danger btn-sm" :disabled="actionBusy" @click="handleDelete">
                <i class="bi bi-trash me-1"></i>Delete Repository
              </button>
            </div>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>
