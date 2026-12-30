export type Visibility = 'public' | 'private';
export type RepoMode = 'mirror' | 'native';

export interface MeResponse {
  authenticated: boolean;
  auth_enabled: boolean;
  email: string | null;
  name: string | null;
  is_admin: boolean;
  default_owner: string;
  public_url: string;
}

export interface RepoView {
  id: string;
  owner: string;
  name: string;
  description: string;
  visibility: Visibility;
  mode: RepoMode;
  default_branch: string;
  mirror_url: string | null;
  mirror_enabled: boolean;
  mirror_interval_secs: number;
  last_synced_at: string | null;
  last_sync_status: string | null;
  last_sync_error: string | null;
  owner_email: string;
  created_at: string;
  updated_at: string;
  clone_url: string;
  can_manage: boolean;
}

export interface MirrorSyncLog {
  id: number;
  repo_id: string;
  started_at: string;
  finished_at: string | null;
  status: string;
  message: string;
}

export interface RepoDetail extends RepoView {
  sync_logs: MirrorSyncLog[];
}

export interface RefInfo {
  name: string;
  full_name: string;
  kind: 'branch' | 'tag';
  oid: string;
}

export interface TreeEntry {
  mode: string;
  kind: 'blob' | 'tree' | 'commit';
  oid: string;
  size: number | null;
  name: string;
  path: string;
}

export interface BlobContent {
  path: string;
  git_ref: string;
  size: number;
  is_binary: boolean;
  truncated: boolean;
  content: string | null;
}

export interface TreeResponse {
  git_ref: string;
  path: string;
  entries: TreeEntry[];
  readme: BlobContent | null;
}

export interface CommitSummary {
  oid: string;
  short_oid: string;
  author_name: string;
  author_email: string;
  authored_at: string;
  subject: string;
}

export interface CommitDetail {
  oid: string;
  short_oid: string;
  parents: string[];
  author_name: string;
  author_email: string;
  authored_at: string;
  subject: string;
  body: string;
  diff: string;
  diff_truncated: boolean;
}

export interface AccessTokenRecord {
  id: string;
  user_email: string;
  name: string;
  token_prefix: string;
  scopes: string[];
  last_used_at: string | null;
  expires_at: string | null;
  revoked: boolean;
  created_at: string;
}

export interface CreateTokenResponse {
  token: string;
  record: AccessTokenRecord;
}

export interface DiscoveredRepo {
  owner: string;
  name: string;
  full_name: string;
  visibility: Visibility;
  description: string;
  default_branch: string;
  fork: boolean;
  archived: boolean;
  clone_url: string;
  existing_mode: RepoMode | null;
}

export interface ImportItemResult {
  owner: string;
  name: string;
  status: string;
  error: string | null;
}

export interface GitHubImportResponse {
  dry_run: boolean;
  discovered_count: number;
  discovered: DiscoveredRepo[];
  imported: number;
  updated: number;
  skipped_native: number;
  errors: number;
  results: ImportItemResult[];
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const resp = await fetch(path, {
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      ...(init?.headers ?? {}),
    },
    ...init,
  });
  if (!resp.ok) {
    let message = `Request failed (${resp.status})`;
    try {
      const body = await resp.json();
      if (body && typeof body.error === 'string') {
        message = body.error;
      }
    } catch {
      // ignore non-JSON body
    }
    throw new Error(message);
  }
  if (resp.status === 204) {
    return undefined as T;
  }
  return (await resp.json()) as T;
}

export const api = {
  me: () => request<MeResponse>('/api/me'),
  logout: () => request<void>('/auth/logout', { method: 'POST' }),

  listRepos: (params?: { q?: string; visibility?: string; mode?: string }) => {
    const qs = new URLSearchParams();
    if (params?.q) qs.set('q', params.q);
    if (params?.visibility) qs.set('visibility', params.visibility);
    if (params?.mode) qs.set('mode', params.mode);
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return request<RepoView[]>(`/api/repos${suffix}`);
  },
  createRepo: (payload: {
    owner?: string;
    name: string;
    description?: string;
    visibility: Visibility;
    default_branch?: string;
  }) => request<RepoView>('/api/repos', { method: 'POST', body: JSON.stringify(payload) }),
  getRepo: (owner: string, name: string) =>
    request<RepoDetail>(`/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}`),
  updateRepo: (
    owner: string,
    name: string,
    payload: {
      description?: string;
      visibility?: Visibility;
      mirror_enabled?: boolean;
      mirror_interval_secs?: number;
    },
  ) =>
    request<RepoView>(`/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}`, {
      method: 'PATCH',
      body: JSON.stringify(payload),
    }),
  deleteRepo: (owner: string, name: string) =>
    request<void>(`/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}`, {
      method: 'DELETE',
    }),
  syncRepo: (owner: string, name: string) =>
    request<RepoView>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/sync`,
      { method: 'POST' },
    ),
  promoteRepo: (owner: string, name: string) =>
    request<RepoView>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/promote`,
      { method: 'POST' },
    ),

  getRefs: (owner: string, name: string) =>
    request<RefInfo[]>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/refs`,
    ),
  getTree: (owner: string, name: string, ref?: string, path?: string) => {
    const qs = new URLSearchParams();
    if (ref) qs.set('ref', ref);
    if (path) qs.set('path', path);
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return request<TreeResponse>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/tree${suffix}`,
    );
  },
  getBlob: (owner: string, name: string, ref: string, path: string) => {
    const qs = new URLSearchParams({ ref, path });
    return request<BlobContent>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/blob?${qs.toString()}`,
    );
  },
  getCommits: (owner: string, name: string, ref?: string, limit = 30, skip = 0) => {
    const qs = new URLSearchParams({ limit: String(limit), skip: String(skip) });
    if (ref) qs.set('ref', ref);
    return request<CommitSummary[]>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/commits?${qs.toString()}`,
    );
  },
  getCommit: (owner: string, name: string, sha: string) =>
    request<CommitDetail>(
      `/api/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/commits/${encodeURIComponent(sha)}`,
    ),

  importGitHub: (payload: {
    github_token?: string;
    include_private: boolean;
    include_forks: boolean;
    include_orgs: boolean;
    dry_run: boolean;
    target_owner?: string;
    sync_now: boolean;
  }) =>
    request<GitHubImportResponse>('/api/import/github', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  listTokens: () => request<AccessTokenRecord[]>('/api/tokens'),
  createToken: (payload: { name: string; scopes: string[]; expires_in_days?: number | null }) =>
    request<CreateTokenResponse>('/api/tokens', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  revokeToken: (id: string) =>
    request<void>(`/api/tokens/${encodeURIComponent(id)}`, { method: 'DELETE' }),
};
