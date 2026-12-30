<script setup lang="ts">
import { onMounted, ref, watch } from 'vue';
import { api, type MeResponse, type RepoView, type Visibility } from '../api';

const props = defineProps<{ me: MeResponse | null }>();
const emit = defineEmits<{ (e: 'open', owner: string, name: string): void }>();

const repos = ref<RepoView[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);

const search = ref('');
const visFilter = ref<'' | 'public' | 'private'>('');
const modeFilter = ref<'' | 'mirror' | 'native'>('');

const showCreate = ref(false);
const createOwner = ref('');
const createName = ref('');
const createDesc = ref('');
const createVis = ref<Visibility>('private');
const createBranch = ref('main');
const creating = ref(false);
const createError = ref<string | null>(null);

async function loadRepos() {
  loading.value = true;
  error.value = null;
  try {
    repos.value = await api.listRepos({
      q: search.value || undefined,
      visibility: visFilter.value || undefined,
      mode: modeFilter.value || undefined,
    });
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    loading.value = false;
  }
}

async function handleCreate() {
  creating.value = true;
  createError.value = null;
  try {
    const created = await api.createRepo({
      owner: createOwner.value.trim() || undefined,
      name: createName.value.trim(),
      description: createDesc.value.trim(),
      visibility: createVis.value,
      default_branch: createBranch.value.trim() || 'main',
    });
    showCreate.value = false;
    createName.value = '';
    createDesc.value = '';
    emit('open', created.owner, created.name);
  } catch (e) {
    createError.value = e instanceof Error ? e.message : String(e);
  } finally {
    creating.value = false;
  }
}

function formatDate(iso: string | null): string {
  if (!iso) return 'Never';
  return new Date(iso).toLocaleString();
}

watch([visFilter, modeFilter], () => loadRepos());
onMounted(() => {
  if (props.me?.default_owner) {
    createOwner.value = props.me.default_owner;
  }
  loadRepos();
});
</script>

<template>
  <div>
    <div class="d-flex flex-wrap justify-content-between align-items-center gap-2 mb-3">
      <h4 class="mb-0">Repositories <span class="badge text-bg-secondary">{{ repos.length }}</span></h4>
      <button v-if="me?.authenticated" class="btn btn-primary btn-sm" @click="showCreate = !showCreate">
        <i class="bi bi-plus-lg me-1"></i>New Repository
      </button>
    </div>

    <div v-if="showCreate" class="card mb-4 border-primary">
      <div class="card-header d-flex justify-content-between align-items-center">
        <span class="fw-semibold">Create Native Repository</span>
        <button class="btn-close" @click="showCreate = false"></button>
      </div>
      <form class="card-body" @submit.prevent="handleCreate">
        <div v-if="createError" class="alert alert-danger py-2">{{ createError }}</div>
        <div class="row g-3">
          <div class="col-md-4">
            <label class="form-label small">Owner</label>
            <input v-model="createOwner" class="form-control form-control-sm" :placeholder="me?.default_owner || 'jetcar'" />
          </div>
          <div class="col-md-5">
            <label class="form-label small">Repository Name *</label>
            <input v-model="createName" class="form-control form-control-sm" required placeholder="my-service" />
          </div>
          <div class="col-md-3">
            <label class="form-label small">Visibility</label>
            <select v-model="createVis" class="form-select form-select-sm">
              <option value="private">Private</option>
              <option value="public">Public</option>
            </select>
          </div>
          <div class="col-md-9">
            <label class="form-label small">Description</label>
            <input v-model="createDesc" class="form-control form-control-sm" placeholder="Optional description" />
          </div>
          <div class="col-md-3">
            <label class="form-label small">Default Branch</label>
            <input v-model="createBranch" class="form-control form-control-sm" placeholder="main" />
          </div>
        </div>
        <div class="mt-3 d-flex gap-2">
          <button type="submit" class="btn btn-primary btn-sm" :disabled="creating">
            {{ creating ? 'Creating...' : 'Create Repository' }}
          </button>
          <button type="button" class="btn btn-outline-secondary btn-sm" @click="showCreate = false">Cancel</button>
        </div>
      </form>
    </div>

    <div class="row g-2 mb-3">
      <div class="col-md-5">
        <form class="input-group input-group-sm" @submit.prevent="loadRepos">
          <input v-model="search" class="form-control" placeholder="Search repositories..." />
          <button class="btn btn-outline-secondary" type="submit"><i class="bi bi-search"></i></button>
        </form>
      </div>
      <div class="col-md-7 d-flex flex-wrap gap-2 justify-content-md-end">
        <div class="btn-group btn-group-sm">
          <button class="btn" :class="visFilter === '' ? 'btn-secondary' : 'btn-outline-secondary'" @click="visFilter = ''">All</button>
          <button class="btn" :class="visFilter === 'public' ? 'btn-secondary' : 'btn-outline-secondary'" @click="visFilter = 'public'">Public</button>
          <button class="btn" :class="visFilter === 'private' ? 'btn-secondary' : 'btn-outline-secondary'" @click="visFilter = 'private'">Private</button>
        </div>
        <div class="btn-group btn-group-sm">
          <button class="btn" :class="modeFilter === '' ? 'btn-secondary' : 'btn-outline-secondary'" @click="modeFilter = ''">All Modes</button>
          <button class="btn" :class="modeFilter === 'mirror' ? 'btn-info' : 'btn-outline-secondary'" @click="modeFilter = 'mirror'">Mirrors</button>
          <button class="btn" :class="modeFilter === 'native' ? 'btn-success' : 'btn-outline-secondary'" @click="modeFilter = 'native'">Native</button>
        </div>
      </div>
    </div>

    <div v-if="error" class="alert alert-danger">{{ error }}</div>
    <div v-else-if="loading" class="text-center py-5 text-secondary">Loading repositories...</div>
    <div v-else-if="repos.length === 0" class="card">
      <div class="card-body text-center py-5 text-secondary">
        <i class="bi bi-inbox fs-1 d-block mb-2"></i>
        No repositories found.
        <span v-if="!me?.authenticated"> Sign in with Passi to see private repositories.</span>
      </div>
    </div>

    <div v-else class="list-group">
      <a
        v-for="repo in repos"
        :key="repo.id"
        href="#"
        class="list-group-item list-group-item-action py-3"
        @click.prevent="emit('open', repo.owner, repo.name)"
      >
        <div class="d-flex justify-content-between align-items-start gap-2 flex-wrap">
          <div>
            <div class="d-flex align-items-center gap-2 flex-wrap">
              <span class="fw-semibold text-primary fs-6">{{ repo.owner }} / {{ repo.name }}</span>
              <span class="badge" :class="repo.visibility === 'public' ? 'text-bg-success' : 'text-bg-warning'">
                <i class="bi me-1" :class="repo.visibility === 'public' ? 'bi-globe' : 'bi-lock-fill'"></i>
                {{ repo.visibility }}
              </span>
              <span class="badge" :class="repo.mode === 'mirror' ? 'text-bg-info' : 'text-bg-secondary'">
                <i class="bi me-1" :class="repo.mode === 'mirror' ? 'bi-arrow-repeat' : 'bi-hdd-stack'"></i>
                {{ repo.mode === 'mirror' ? 'GitHub Mirror' : 'Native' }}
              </span>
              <span
                v-if="repo.mode === 'mirror' && repo.last_sync_status"
                class="badge"
                :class="repo.last_sync_status === 'ok' ? 'text-bg-dark border border-success text-success' : 'text-bg-danger'"
              >
                sync: {{ repo.last_sync_status }}
              </span>
            </div>
            <p v-if="repo.description" class="mb-1 mt-1 small text-secondary">{{ repo.description }}</p>
          </div>
          <div class="text-end small text-secondary">
            <div>Branch: <code>{{ repo.default_branch }}</code></div>
            <div v-if="repo.mode === 'mirror'">Synced: {{ formatDate(repo.last_synced_at) }}</div>
            <div v-else>Updated: {{ formatDate(repo.updated_at) }}</div>
          </div>
        </div>
      </a>
    </div>
  </div>
</template>
