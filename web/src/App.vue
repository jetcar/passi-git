<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { api, type MeResponse } from './api';
import RepoList from './components/RepoList.vue';
import RepoDetail from './components/RepoDetail.vue';
import GitHubImport from './components/GitHubImport.vue';
import TokenManager from './components/TokenManager.vue';

type Page = 'repos' | 'repo-detail' | 'import' | 'tokens';

const me = ref<MeResponse | null>(null);
const loadingMe = ref(true);
const page = ref<Page>('repos');
const selectedRepo = ref<{ owner: string; name: string } | null>(null);
const authError = ref<string | null>(null);
const sessionEpoch = ref(0);

async function loadMe() {
  loadingMe.value = true;
  try {
    me.value = await api.me();
  } catch (e) {
    authError.value = e instanceof Error ? e.message : String(e);
  } finally {
    loadingMe.value = false;
  }
}

function openRepo(owner: string, name: string) {
  selectedRepo.value = { owner, name };
  page.value = 'repo-detail';
  window.history.pushState({}, '', `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}`);
}

function navigate(target: Page) {
  page.value = target;
  if (target !== 'repo-detail') {
    selectedRepo.value = null;
    const path = target === 'repos' ? '/' : `/${target}`;
    window.history.pushState({}, '', path);
  }
}

function syncFromUrl() {
  const path = window.location.pathname;
  const repoMatch = /^\/repos\/([^/]+)\/([^/]+)$/.exec(path);
  if (repoMatch) {
    selectedRepo.value = {
      owner: decodeURIComponent(repoMatch[1]),
      name: decodeURIComponent(repoMatch[2]),
    };
    page.value = 'repo-detail';
  } else if (path === '/import') {
    page.value = 'import';
  } else if (path === '/tokens') {
    page.value = 'tokens';
  } else {
    page.value = 'repos';
  }
}

async function doLogout() {
  try {
    await api.logout();
  } finally {
    await loadMe();
    sessionEpoch.value += 1;
    navigate('repos');
  }
}

onMounted(() => {
  syncFromUrl();
  window.addEventListener('popstate', syncFromUrl);
  loadMe();
});
</script>

<template>
  <div class="min-vh-100 d-flex flex-column">
    <nav class="navbar navbar-expand-md bg-body border-bottom sticky-top">
      <div class="container">
        <a class="navbar-brand fw-semibold d-flex align-items-center gap-2" href="/" @click.prevent="navigate('repos')">
          <i class="bi bi-git text-primary fs-4"></i>
          <span>Passi Git</span>
        </a>

        <div class="d-flex align-items-center gap-2 flex-wrap">
          <button
            class="btn btn-sm"
            :class="page === 'repos' || page === 'repo-detail' ? 'btn-primary' : 'btn-outline-secondary'"
            @click="navigate('repos')"
          >
            <i class="bi bi-journals me-1"></i>Repositories
          </button>

          <button
            v-if="me?.is_admin"
            class="btn btn-sm"
            :class="page === 'import' ? 'btn-primary' : 'btn-outline-secondary'"
            @click="navigate('import')"
          >
            <i class="bi bi-github me-1"></i>GitHub Import
          </button>

          <button
            v-if="me?.authenticated"
            class="btn btn-sm"
            :class="page === 'tokens' ? 'btn-primary' : 'btn-outline-secondary'"
            @click="navigate('tokens')"
          >
            <i class="bi bi-key me-1"></i>Tokens
          </button>

          <div class="vr mx-1 d-none d-sm-block"></div>

          <template v-if="!loadingMe">
            <template v-if="me?.authenticated">
              <span class="badge text-bg-secondary py-2 px-2">
                <i class="bi bi-person-circle me-1"></i>{{ me.email }}
                <span v-if="me.is_admin" class="ms-1 text-warning">(admin)</span>
              </span>
              <button v-if="me.auth_enabled" class="btn btn-sm btn-outline-danger" @click="doLogout">
                <i class="bi bi-box-arrow-right"></i>
              </button>
            </template>
            <a v-else href="/auth/login?return_url=/" class="btn btn-sm btn-success">
              <i class="bi bi-shield-lock me-1"></i>Sign in with Passi
            </a>
          </template>
        </div>
      </div>
    </nav>

    <main class="container py-4 flex-grow-1">
      <div v-if="authError" class="alert alert-danger">{{ authError }}</div>

      <RepoList
        v-if="page === 'repos'"
        :key="sessionEpoch"
        :me="me"
        @open="openRepo"
      />

      <RepoDetail
        v-else-if="page === 'repo-detail' && selectedRepo"
        :owner="selectedRepo.owner"
        :name="selectedRepo.name"
        :me="me"
        @back="navigate('repos')"
        @deleted="navigate('repos')"
      />

      <GitHubImport
        v-else-if="page === 'import'"
        :me="me"
        @open="openRepo"
      />

      <TokenManager
        v-else-if="page === 'tokens'"
        :me="me"
      />
    </main>

    <footer class="border-top py-3 text-center text-secondary small">
      Passi Git · Rust VCS &amp; GitHub Pull-Mirror · Passi OIDC
    </footer>
  </div>
</template>
