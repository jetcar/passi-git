<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { api, type AccessTokenRecord, type MeResponse } from '../api';

defineProps<{ me: MeResponse | null }>();

const tokens = ref<AccessTokenRecord[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);

const name = ref('');
const scopeRead = ref(true);
const scopeWrite = ref(true);
const scopeAdmin = ref(false);
const expiresDays = ref<number | null>(90);
const createdPlaintext = ref<string | null>(null);
const creating = ref(false);

async function loadTokens() {
  loading.value = true;
  error.value = null;
  try {
    tokens.value = await api.listTokens();
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    loading.value = false;
  }
}

async function handleCreate() {
  creating.value = true;
  error.value = null;
  createdPlaintext.value = null;
  const scopes: string[] = [];
  if (scopeRead.value) scopes.push('read');
  if (scopeWrite.value) scopes.push('write');
  if (scopeAdmin.value) scopes.push('admin');
  if (scopes.length === 0) scopes.push('read');

  try {
    const res = await api.createToken({
      name: name.value.trim(),
      scopes,
      expires_in_days: expiresDays.value || null,
    });
    createdPlaintext.value = res.token;
    name.value = '';
    await loadTokens();
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    creating.value = false;
  }
}

async function handleRevoke(id: string) {
  if (!window.confirm('Revoke this access token?')) return;
  try {
    await api.revokeToken(id);
    await loadTokens();
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  }
}

async function copyToken() {
  if (createdPlaintext.value) {
    await navigator.clipboard.writeText(createdPlaintext.value);
  }
}

onMounted(loadTokens);
</script>

<template>
  <div>
    <h4 class="mb-3"><i class="bi bi-key me-2"></i>Personal Access Tokens</h4>
    <p class="small text-secondary">
      Use a Personal Access Token as your HTTPS password for <code>git clone</code> / <code>git push</code>
      (and future <code>docker login git.passi.cloud</code>).
    </p>

    <div v-if="createdPlaintext" class="alert alert-success">
      <div class="fw-semibold mb-1">Token created — copy it now, it will not be shown again:</div>
      <div class="input-group input-group-sm">
        <input class="form-control font-monospace" :value="createdPlaintext" readonly />
        <button class="btn btn-outline-light" @click="copyToken"><i class="bi bi-clipboard"></i> Copy</button>
      </div>
    </div>

    <div v-if="error" class="alert alert-danger">{{ error }}</div>

    <div class="card mb-4">
      <div class="card-header fw-semibold">Create New Token</div>
      <form class="card-body" @submit.prevent="handleCreate">
        <div class="row g-3 align-items-end">
          <div class="col-md-5">
            <label class="form-label small">Token Name *</label>
            <input v-model="name" class="form-control form-control-sm" required placeholder="workstation-git" />
          </div>
          <div class="col-md-3">
            <label class="form-label small">Expires (days, blank = never)</label>
            <input v-model.number="expiresDays" type="number" min="1" max="3650" class="form-control form-control-sm" />
          </div>
          <div class="col-md-4 d-flex gap-3 pb-1 small">
            <div class="form-check">
              <input id="scR" v-model="scopeRead" class="form-check-input" type="checkbox" />
              <label class="form-check-label" for="scR">read</label>
            </div>
            <div class="form-check">
              <input id="scW" v-model="scopeWrite" class="form-check-input" type="checkbox" />
              <label class="form-check-label" for="scW">write</label>
            </div>
            <div v-if="me?.is_admin" class="form-check">
              <input id="scA" v-model="scopeAdmin" class="form-check-input" type="checkbox" />
              <label class="form-check-label" for="scA">admin</label>
            </div>
          </div>
        </div>
        <button type="submit" class="btn btn-primary btn-sm mt-3" :disabled="creating">
          {{ creating ? 'Generating...' : 'Generate Token' }}
        </button>
      </form>
    </div>

    <div class="card">
      <div class="card-header fw-semibold">Active Tokens</div>
      <div v-if="loading" class="card-body text-secondary text-center">Loading...</div>
      <div v-else-if="tokens.length === 0" class="card-body text-secondary text-center">No active tokens.</div>
      <div v-else class="table-responsive">
        <table class="table table-sm mb-0 small">
          <thead>
            <tr>
              <th>Name</th>
              <th>Prefix</th>
              <th>Scopes</th>
              <th>Last Used</th>
              <th>Expires</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="t in tokens" :key="t.id">
              <td class="fw-semibold">{{ t.name }}</td>
              <td><code>{{ t.token_prefix }}...</code></td>
              <td>
                <span v-for="s in t.scopes" :key="s" class="badge text-bg-secondary me-1">{{ s }}</span>
              </td>
              <td class="text-secondary">{{ t.last_used_at ? new Date(t.last_used_at).toLocaleString() : 'Never' }}</td>
              <td class="text-secondary">{{ t.expires_at ? new Date(t.expires_at).toLocaleDateString() : 'Never' }}</td>
              <td class="text-end">
                <button class="btn btn-outline-danger btn-sm py-0" @click="handleRevoke(t.id)">Revoke</button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>
