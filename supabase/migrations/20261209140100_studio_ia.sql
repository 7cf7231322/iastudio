create extension if not exists pgcrypto;

create table if not exists public.profiles (
  id uuid primary key references auth.users(id) on delete cascade,
  display_name text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table if not exists public.conversations (
  id text not null,
  user_id uuid not null references auth.users(id) on delete cascade,
  title text not null default 'Nouvelle conversation',
  messages jsonb not null default '[]'::jsonb,
  updated_at timestamptz not null default now(),
  primary key(user_id, id)
);

create index if not exists conversations_user_updated_idx
  on public.conversations(user_id, updated_at desc);

create table if not exists public.cloud_settings (
  user_id uuid primary key references auth.users(id) on delete cascade,
  settings jsonb not null default '{}'::jsonb,
  updated_at timestamptz not null default now()
);

create table if not exists public.project_files (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null references auth.users(id) on delete cascade,
  project_path text not null,
  relative_path text not null,
  content text,
  mime_type text,
  sha256 text,
  updated_at timestamptz not null default now(),
  unique(user_id, project_path, relative_path)
);

create index if not exists project_files_user_project_idx
  on public.project_files(user_id, project_path);

alter table public.profiles enable row level security;
alter table public.conversations enable row level security;
alter table public.cloud_settings enable row level security;
alter table public.project_files enable row level security;

create policy "profiles_select_own" on public.profiles
  for select using (auth.uid() = id);
create policy "profiles_insert_own" on public.profiles
  for insert with check (auth.uid() = id);
create policy "profiles_update_own" on public.profiles
  for update using (auth.uid() = id) with check (auth.uid() = id);

create policy "conversations_select_own" on public.conversations
  for select using (auth.uid() = user_id);
create policy "conversations_insert_own" on public.conversations
  for insert with check (auth.uid() = user_id);
create policy "conversations_update_own" on public.conversations
  for update using (auth.uid() = user_id) with check (auth.uid() = user_id);
create policy "conversations_delete_own" on public.conversations
  for delete using (auth.uid() = user_id);

create policy "settings_select_own" on public.cloud_settings
  for select using (auth.uid() = user_id);
create policy "settings_upsert_own" on public.cloud_settings
  for insert with check (auth.uid() = user_id);
create policy "settings_update_own" on public.cloud_settings
  for update using (auth.uid() = user_id) with check (auth.uid() = user_id);

create policy "project_files_select_own" on public.project_files
  for select using (auth.uid() = user_id);
create policy "project_files_insert_own" on public.project_files
  for insert with check (auth.uid() = user_id);
create policy "project_files_update_own" on public.project_files
  for update using (auth.uid() = user_id) with check (auth.uid() = user_id);
create policy "project_files_delete_own" on public.project_files
  for delete using (auth.uid() = user_id);

insert into storage.buckets (id, name, public, file_size_limit, allowed_mime_types)
values (
  'studio-attachments',
  'studio-attachments',
  false,
  33554432,
  array['image/png','image/jpeg','image/webp']
)
on conflict (id) do update set
  public = excluded.public,
  file_size_limit = excluded.file_size_limit,
  allowed_mime_types = excluded.allowed_mime_types;

create policy "attachments_select_own" on storage.objects
  for select using (
    bucket_id = 'studio-attachments'
    and (storage.foldername(name))[1] = auth.uid()::text
  );
create policy "attachments_insert_own" on storage.objects
  for insert with check (
    bucket_id = 'studio-attachments'
    and (storage.foldername(name))[1] = auth.uid()::text
  );
create policy "attachments_delete_own" on storage.objects
  for delete using (
    bucket_id = 'studio-attachments'
    and (storage.foldername(name))[1] = auth.uid()::text
  );
