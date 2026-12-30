<script setup lang="ts">
import { ref } from 'vue';
import { api, type GitHubImportResponse, type MeResponse } from '../api';

defineProps<{ me: MeResponse | null }>();
const emit = defineEmits<{ (e: 'open', owner: string, name: string): void }>();

const githubToken = ref('');
const includePrivate = ref(true);
const includeForks = ref(false);
const includeOrgs = ref(false);
const syncNow = ref(true);
const targetOwner = ref('');

const busy = ref(false);
const error = ref<string | null>(null);
const response = ref<GitHubImportResponse | null>(null);

async function runImport(dryRun: boolean) {
  busy.value = true;
  error.value = null;
  try {
    response.value = await api.importGitHub({
      github_token: githubToken.value.trim() || undefined,
      include_private: includePrivate.value,
      include_forks: includeForks.value,
      include_orgs: includeOrgs.value,
      dry_run: dryRun,
      target_owner: targetOwner.value.trim() || undefined,
      sync_now: syncNow.value,
    });
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div>
    <h4 class="mb-3"><i class="bi bi-github me-2"></i>Import &amp; Mirror from GitHub</h4>

    <div class="card mb-4">
      <div class="card-body">
        <p class="small text-secondary">
          Discovers all repositories from your GitHub account and registers them as automatic
          <strong>Pull Mirrors</strong> (preserving public/private visibility). Repositories already
          promoted to <strong>Native</strong> mode are never overwritten.
        </p>

        <div class="row g-3 mb-3">
          <div class="col-md-7">
            <label class="form-label small">GitHub Personal Access Token (optional if configured on server)</label>
            <input
              v-model="githubToken"
              type="password"
              class="form-control form-control-sm"
              placeholder="ghp_... or github_pat_... (leave blank to use server PASSI_GIT_GITHUB_TOKEN)"
            />
          </div>
          <div class="col-md-5">
            <label class="form-label small">Target Owner Namespace (optional)</label>
            <input
              v-model="targetOwner"
              class="form-control form-control-sm"
              placeholder="Leave blank to keep GitHub owner login"
            />
          </div>
        </div>

        <div class="d-flex flex-wrap gap-4 mb-3 small">
          <div class="form-check">
            <input id="incPriv" v-model="includePrivate" class="form-check-input" type="checkbox" />
            <label class="form-check-label" for="incPriv">Include private repos</label>
          </div>
          <div class="form-check">
            <input id="incForks" v-model="includeForks" class="form-check-input" type="checkbox" />
            <label class="form-check-label" for="incForks">Include forks</label>
          </div>
          <div class="form-check">
            <input id="incOrgs" v-model="includeOrgs" class="form-check-input" type="checkbox" />
            <label class="form-check-label" for="incOrgs">Include org repos</label>
          </div>
          <div class="form-check">
            <input id="syncNow" v-model="syncNow" class="form-check-input" type="checkbox" />
            <label class="form-check-label" for="syncNow">Fetch commits immediately</label>
          </div>
        </div>

        <div class="d-flex gap-2">
          <button class="btn btn-outline-primary btn-sm" :disabled="busy" @click="runImport(true)">
            <i class="bi bi-search me-1"></i>{{ busy ? 'Working...' : 'Preview GitHub Repos' }}
          </button>
          <button class="btn btn-primary btn-sm" :disabled="busy" @click="runImport(false)">
            <i class="bi bi-cloud-download me-1"></i>{{ busy ? 'Importing...' : 'Import & Mirror All' }}
          </button>
        </div>
      </div>
    </div>

    <div v-if="error" class="alert alert-danger">{{ error }}</div>

    <div v-if="response" class="card">
      <div class="card-header d-flex justify-content-between align-items-center flex-wrap gap-2">
        <span class="fw-semibold">
          {{ response.dry_run ? 'Preview' : 'Import Summary' }}: {{ response.discovered_count }} repositories
        </span>
        <div v-if="!response.dry_run" class="d-flex gap-2 small">
          <span class="badge text-bg-success">Imported: {{ response.imported }}</span>
          <span class="badge text-bg-info">Updated: {{ response.updated }}</span>
          <span class="badge text-bg-secondary">Skipped Native: {{ response.skipped_native }}</span>
          <span v-if="response.errors > 0" class="badge text-bg-danger">Errors: {{ response.errors }}</span>
        </div>
      </div>
      <div class="table-responsive">
        <table class="table table-sm table-hover mb-0 small">
          <thead>
            <tr>
              <th>Repository</th>
              <th>Visibility</th>
              <th>Branch</th>
              <th>Status</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in response.discovered" :key="`${item.owner}/${item.name}`">
              <td>
                <a
                  v-if="!response.dry_run"
                  href="#"
                  class="text-decoration-none fw-semibold"
                  @click.prevent="emit('open', item.owner, item.name)"
                >
                  {{ item.owner }}/{{ item.name }}
                </a>
                <span v-else class="fw-semibold">{{ item.owner }}/{{ item.name }}</span>
                <span v-if="item.fork" class="badge text-bg-secondary ms-1">fork</span>
                <span v-if="item.archived" class="badge text-bg-dark ms-1">archived</span>
              </td>
              <td>
                <span class="badge" :class="item.visibility === 'public' ? 'text-bg-success' : 'text-bg-warning'">
                  {{ item.visibility }}
                </span>
              </td>
              <td><code>{{ item.default_branch }}</code></td>
              <td>
                <template v-if="response.dry_run">
                  <span v-if="item.existing_mode" class="badge text-bg-secondary">exists ({{ item.existing_mode }})</span>
                  <span v-else class="badge text-bg-primary">new</span>
                </template>
                <template v-else>
                  <span
                    v-for="res in response.results.filter((r) => r.owner === item.owner && r.name === item.name)"
                    :key="res.status"
                    class="badge"
                    :class="res.status === 'error' ? 'text-bg-danger' : 'text-bg-success'"
                    :title="res.error || ''"
                  >
                    {{ res.status }}{{ res.error ? `: ${res.error}` : '' }}
                  </span>
                </template>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>
