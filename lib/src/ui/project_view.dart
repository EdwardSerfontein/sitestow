import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../app_state.dart';
import '../format.dart';
import '../rust/api/app.dart' as core;
import '../rust/api/types.dart';
import 'copy_form.dart';
import 'dialogs.dart';
import 'search_view.dart';

class ProjectView extends StatelessWidget {
  const ProjectView({super.key, required this.state, required this.project});

  final AppState state;
  final ProjectInfo project;

  Future<void> _run(BuildContext context, Future<Object?> Function() action) async {
    try {
      await action();
    } catch (e) {
      if (context.mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
      }
    }
  }

  Future<void> _confirmDelete(BuildContext context) async {
    var deleteFiles = false;
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setState) => AlertDialog(
          title: Text('Delete “${project.name}”?'),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text('It is removed from Sitestow’s list.'),
              const SizedBox(height: 8),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                value: deleteFiles,
                onChanged: (v) => setState(() => deleteFiles = v ?? false),
                title: const Text('Also delete the copied files'),
                subtitle: Text(project.folder),
              ),
            ],
          ),
          actions: [
            TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Cancel')),
            FilledButton(
              style: FilledButton.styleFrom(
                  backgroundColor: Theme.of(ctx).colorScheme.error,
                  foregroundColor: Theme.of(ctx).colorScheme.onError),
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('Delete'),
            ),
          ],
        ),
      ),
    );
    if (ok == true && context.mounted) {
      await _run(context, () => state.delete(project.id, deleteFiles: deleteFiles));
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final live = state.progress[project.id];
    final st = state.stateOf(project);
    final running = isBusy(st);
    final hasCopy = File('${project.folder}${Platform.pathSeparator}index.html').existsSync();
    final details = state.selectedDetails;

    final pages = live?.pages ?? project.pages;
    final files = live?.files ?? project.files;
    final bytes = live?.bytes ?? project.bytes;
    final failed = live?.failed ?? project.failed;
    final queued = live?.queued ?? project.queued;
    final skipped = live?.skipped ?? details?.skipped.fold<int>(0, (a, g) => a + g.count) ?? 0;
    final message = live != null && (running || live.message.isNotEmpty) ? live.message : project.message;

    Widget primary;
    if (running) {
      primary = FilledButton.tonalIcon(
        onPressed: st == ProjectState.building ? null : () => _run(context, () => state.pause(project.id)),
        icon: const Icon(Icons.pause),
        label: const Text('Pause'),
      );
    } else if (st == ProjectState.notStarted) {
      primary = FilledButton.icon(
        onPressed: () => _run(context, () => state.startCopy(project.id)),
        icon: const Icon(Icons.play_arrow),
        label: const Text('Start copy'),
      );
    } else if (st == ProjectState.stopped || (queued > 0 && st != ProjectState.complete)) {
      primary = FilledButton.icon(
        onPressed: () => _run(context, () => state.startCopy(project.id)),
        icon: const Icon(Icons.play_arrow),
        label: const Text('Continue'),
      );
    } else {
      primary = FilledButton.icon(
        onPressed: hasCopy ? () => _run(context, () => core.openCopy(id: project.id)) : null,
        icon: const Icon(Icons.open_in_browser),
        label: const Text('Open copy'),
      );
    }

    return DefaultTabController(
      length: 5,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(28, 24, 28, 0),
            child: Row(
              children: [
                SiteIcon(project: project, size: 52),
                const SizedBox(width: 16),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(project.name, style: theme.textTheme.headlineSmall, overflow: TextOverflow.ellipsis),
                      const SizedBox(height: 2),
                      InkWell(
                        onTap: () => core.openUrl(url: project.startUrls.first),
                        child: Text(
                          project.startUrls.join('  ·  '),
                          style: theme.textTheme.bodyMedium?.copyWith(color: scheme.primary),
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 12),
                if (project.signedIn) ...[
                  Tooltip(
                    message: 'A sign-in is kept for this copy and used when copying and updating.',
                    child: Chip(
                      avatar: Icon(Icons.verified_user_outlined, size: 18, color: scheme.primary),
                      label: const Text('Signed in'),
                      visualDensity: VisualDensity.compact,
                    ),
                  ),
                  const SizedBox(width: 8),
                ],
                if (project.settings.renderScripts) ...[
                  Tooltip(
                    message: 'Browser mode: pages are saved as ${state.browser ?? 'the browser'} shows them.',
                    child: Chip(
                      avatar: Icon(Icons.web, size: 18, color: scheme.primary),
                      label: const Text('Browser mode'),
                      visualDensity: VisualDensity.compact,
                    ),
                  ),
                  const SizedBox(width: 8),
                ],
                StateChip(state: st),
              ],
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(28, 18, 28, 0),
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                primary,
                if (!running && st == ProjectState.complete)
                  OutlinedButton.icon(
                    onPressed: () => _run(context, () => state.updateCopy(project.id)),
                    icon: const Icon(Icons.sync),
                    label: const Text('Update'),
                  ),
                if (hasCopy && (running || st != ProjectState.complete))
                  OutlinedButton.icon(
                    onPressed: () => _run(context, () => core.openCopy(id: project.id)),
                    icon: const Icon(Icons.open_in_browser),
                    label: const Text('Open copy'),
                  ),
                OutlinedButton.icon(
                  onPressed: () => _run(context, () => core.openPath(path: project.folder)),
                  icon: const Icon(Icons.folder_open),
                  label: const Text('Show folder'),
                ),
                MenuAnchor(
                  builder: (context, controller, _) => IconButton(
                    tooltip: 'More',
                    onPressed: () => controller.isOpen ? controller.close() : controller.open(),
                    icon: const Icon(Icons.more_vert),
                  ),
                  menuChildren: [
                    MenuItemButton(
                      leadingIcon: const Icon(Icons.tune),
                      onPressed: running ? null : () => showCopyForm(context, state, project: project),
                      child: const Text('Settings…'),
                    ),
                    MenuItemButton(
                      leadingIcon: const Icon(Icons.sync),
                      onPressed: running || st == ProjectState.notStarted
                          ? null
                          : () => _run(context, () => state.updateCopy(project.id)),
                      child: const Text('Update (check the site for changes)'),
                    ),
                    MenuItemButton(
                      leadingIcon: const Icon(Icons.folder_zip_outlined),
                      onPressed: running || !hasCopy
                          ? null
                          : () => _run(context, () async {
                                final path = await core.exportZip(id: project.id);
                                if (path != null && context.mounted) {
                                  ScaffoldMessenger.of(context).showSnackBar(SnackBar(
                                    content: Text('Saved $path'),
                                    persist: false,
                                    action: SnackBarAction(label: 'Show', onPressed: () => core.revealPath(path: path)),
                                  ));
                                }
                                return null;
                              }),
                      child: const Text('Export as zip…'),
                    ),
                    MenuItemButton(
                      leadingIcon: const Icon(Icons.inventory_outlined),
                      onPressed: running || !hasCopy
                          ? null
                          : () => _run(context, () async {
                                final path = await core.exportWarc(id: project.id);
                                if (path != null && context.mounted) {
                                  ScaffoldMessenger.of(context).showSnackBar(SnackBar(
                                    content: Text('Saved $path. It opens in web-archive tools such as ReplayWeb.page.'),
                                    persist: false,
                                    action: SnackBarAction(label: 'Show', onPressed: () => core.revealPath(path: path)),
                                  ));
                                }
                                return null;
                              }),
                      child: const Text('Export as web archive (WARC)…'),
                    ),
                    MenuItemButton(
                      leadingIcon: const Icon(Icons.link),
                      onPressed: !hasCopy
                          ? null
                          : () => _run(context, () async {
                                final url = await core.copyAddress(id: project.id);
                                await Clipboard.setData(ClipboardData(text: url));
                                if (context.mounted) {
                                  ScaffoldMessenger.of(context).showSnackBar(SnackBar(
                                      content: Text('Copied $url. It works on this computer while Sitestow is open.')));
                                }
                                return null;
                              }),
                      child: const Text('Copy local address'),
                    ),
                    const Divider(),
                    MenuItemButton(
                      leadingIcon: const Icon(Icons.login),
                      onPressed: running ? null : () => showSignInDialog(context, state, project),
                      child: Text(project.signedIn ? 'Sign in again…' : 'Sign in to the site…'),
                    ),
                    if (project.signedIn)
                      MenuItemButton(
                        leadingIcon: const Icon(Icons.logout),
                        onPressed: running
                            ? null
                            : () => _run(context, () async {
                                  await state.forgetSignIn(project.id);
                                  if (context.mounted) {
                                    ScaffoldMessenger.of(context)
                                        .showSnackBar(const SnackBar(content: Text('The sign-in was forgotten.')));
                                  }
                                  return null;
                                }),
                        child: const Text('Forget the sign-in'),
                      ),
                    const Divider(),
                    MenuItemButton(
                      leadingIcon: Icon(Icons.delete_outline, color: scheme.error),
                      onPressed: running ? null : () => _confirmDelete(context),
                      child: Text('Delete…', style: TextStyle(color: scheme.error)),
                    ),
                  ],
                ),
              ],
            ),
          ),
          if (message.isNotEmpty)
            Padding(
              padding: const EdgeInsets.fromLTRB(28, 14, 28, 0),
              child: Text(message,
                  style: theme.textTheme.bodyMedium?.copyWith(
                      color: st == ProjectState.failed ? scheme.error : scheme.onSurfaceVariant)),
            ),
          Padding(
            padding: const EdgeInsets.fromLTRB(28, 16, 28, 0),
            child: Wrap(
              spacing: 12,
              runSpacing: 12,
              children: [
                _Stat(label: 'Pages', value: formatCount(pages), icon: Icons.article_outlined),
                _Stat(label: 'Files', value: formatCount(files), icon: Icons.insert_drive_file_outlined),
                _Stat(label: 'Size', value: formatBytes(bytes), icon: Icons.storage_outlined),
                if (running) _Stat(label: 'Speed', value: formatSpeed(live?.speedBps ?? 0), icon: Icons.speed),
                if (queued > 0) _Stat(label: 'Waiting', value: formatCount(queued), icon: Icons.schedule),
                _Stat(label: 'Problems', value: formatCount(failed), icon: Icons.error_outline, warn: failed > 0),
              ],
            ),
          ),
          if (running) Padding(padding: const EdgeInsets.fromLTRB(28, 16, 28, 0), child: _ProgressLine(p: live!)),
          if (!running && details?.hint != null)
            Padding(
              padding: const EdgeInsets.fromLTRB(28, 16, 28, 0),
              child: _Banner(
                icon: Icons.lightbulb_outline,
                text: details!.hint!,
                action: state.browser == null ? null : 'Use browser mode',
                onAction: () => _run(context, () async {
                  await state.saveProjectSettings(
                      project.id, project.name, project.settings.copyWith(renderScripts: true));
                  await state.updateCopy(project.id);
                  return null;
                }),
              ),
            ),
          const SizedBox(height: 12),
          TabBar(
            isScrollable: true,
            tabAlignment: TabAlignment.start,
            padding: const EdgeInsets.symmetric(horizontal: 16),
            tabs: [
              const Tab(text: 'Activity'),
              Tab(text: pages > 0 ? 'Pages (${formatCount(pages)})' : 'Pages'),
              Tab(text: failed > 0 ? 'Problems ($failed)' : 'Problems'),
              Tab(text: skipped > 0 ? 'Skipped (${formatCount(skipped)})' : 'Skipped'),
              const Tab(text: 'Changes'),
            ],
          ),
          const Divider(height: 1),
          Expanded(
            child: TabBarView(
              children: [
                _ActivityTab(state: state, project: project, live: live),
                PagesTab(project: project, running: running),
                _ProblemsTab(state: state, project: project, details: details),
                _SkippedTab(state: state, project: project, details: details),
                _ChangesTab(project: project, details: details),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class SiteIcon extends StatelessWidget {
  const SiteIcon({super.key, required this.project, this.size = 40});

  final ProjectInfo project;
  final double size;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final letter = project.name.isEmpty ? '?' : project.name.characters.first.toUpperCase();
    final fallback = Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(color: scheme.primaryContainer, borderRadius: BorderRadius.circular(size / 4)),
      child: Text(letter,
          style: TextStyle(fontSize: size * 0.45, fontWeight: FontWeight.w600, color: scheme.onPrimaryContainer)),
    );
    final icon = project.iconPath;
    if (icon == null || !File(icon).existsSync()) return fallback;
    return ClipRRect(
      borderRadius: BorderRadius.circular(size / 4),
      child: Image.file(File(icon), width: size, height: size, fit: BoxFit.cover,
          errorBuilder: (_, _, _) => fallback),
    );
  }
}

class StateChip extends StatelessWidget {
  const StateChip({super.key, required this.state});

  final ProjectState state;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final (label, color, icon) = switch (state) {
      ProjectState.notStarted => ('Not started', scheme.outline, Icons.radio_button_unchecked),
      ProjectState.copying => ('Copying', scheme.primary, Icons.downloading),
      ProjectState.building => ('Linking pages', scheme.primary, Icons.link),
      ProjectState.stopped => ('Paused', scheme.tertiary, Icons.pause_circle_outline),
      ProjectState.complete => ('Complete', Colors.green.shade600, Icons.check_circle_outline),
      ProjectState.failed => ('Failed', scheme.error, Icons.error_outline),
    };
    return Chip(
      avatar: Icon(icon, size: 18, color: color),
      label: Text(label),
      side: BorderSide(color: color.withValues(alpha: 0.5)),
      visualDensity: VisualDensity.compact,
    );
  }
}

class _Stat extends StatelessWidget {
  const _Stat({required this.label, required this.value, required this.icon, this.warn = false});

  final String label;
  final String value;
  final IconData icon;
  final bool warn;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return Container(
      constraints: const BoxConstraints(minWidth: 120),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
      decoration: BoxDecoration(
        color: scheme.surfaceContainerHighest.withValues(alpha: 0.5),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(icon, size: 20, color: warn ? scheme.error : scheme.onSurfaceVariant),
          const SizedBox(width: 10),
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(value, style: theme.textTheme.titleMedium?.copyWith(color: warn ? scheme.error : null)),
              Text(label, style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant)),
            ],
          ),
        ],
      ),
    );
  }
}

class _ProgressLine extends StatelessWidget {
  const _ProgressLine({required this.p});

  final CopyProgress p;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    double? value;
    String text;
    if (p.state == ProjectState.building) {
      value = p.buildTotal > 0 ? p.buildDone / p.buildTotal : null;
      text = p.buildTotal > 0
          ? 'Linking pages together: ${formatCount(p.buildDone)} of ${formatCount(p.buildTotal)}'
          : (p.message.isEmpty ? 'Finishing…' : p.message);
    } else {
      final total = p.files + p.queued;
      value = total > 0 ? p.files / total : null;
      text = total > 0
          ? '${formatCount(p.files)} of ${formatCount(total)} found so far · ${formatElapsed(p.elapsedSecs)}'
          : (p.message.isEmpty ? 'Starting…' : p.message);
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        ClipRRect(borderRadius: BorderRadius.circular(4), child: LinearProgressIndicator(value: value, minHeight: 6)),
        const SizedBox(height: 6),
        Text(text, style: theme.textTheme.bodySmall),
      ],
    );
  }
}

class _Banner extends StatelessWidget {
  const _Banner({required this.icon, required this.text, this.action, this.onAction});

  final IconData icon;
  final String text;
  final String? action;
  final VoidCallback? onAction;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Container(
      padding: const EdgeInsets.fromLTRB(14, 10, 10, 10),
      decoration: BoxDecoration(color: scheme.tertiaryContainer, borderRadius: BorderRadius.circular(12)),
      child: Row(
        children: [
          Icon(icon, color: scheme.onTertiaryContainer),
          const SizedBox(width: 12),
          Expanded(child: Text(text, style: TextStyle(color: scheme.onTertiaryContainer))),
          if (action != null) ...[
            const SizedBox(width: 12),
            FilledButton.tonal(onPressed: onAction, child: Text(action!)),
          ],
        ],
      ),
    );
  }
}

class _Empty extends StatelessWidget {
  const _Empty({required this.icon, required this.text});

  final IconData icon;
  final String text;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(32),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(icon, size: 40, color: scheme.outline),
            const SizedBox(height: 12),
            Text(text, textAlign: TextAlign.center, style: TextStyle(color: scheme.onSurfaceVariant)),
          ],
        ),
      ),
    );
  }
}

class _ActivityTab extends StatelessWidget {
  const _ActivityTab({required this.state, required this.project, required this.live});

  final AppState state;
  final ProjectInfo project;
  final CopyProgress? live;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final p = live;
    final running = p != null && isBusy(p.state);
    final preview = core.previewCopy(urls: project.startUrls.join('\n'), settings: project.settings);
    final sep = Platform.pathSeparator;

    return ListView(
      padding: const EdgeInsets.fromLTRB(28, 16, 28, 24),
      children: [
        if (running && p.active.isNotEmpty) ...[
          Text('Fetching now', style: theme.textTheme.titleSmall),
          const SizedBox(height: 4),
          for (final url in p.active)
            ListTile(
              dense: true,
              contentPadding: EdgeInsets.zero,
              leading: const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2)),
              title: Text(url, maxLines: 1, overflow: TextOverflow.ellipsis),
            ),
          const SizedBox(height: 12),
        ],
        if (p != null && p.recent.isNotEmpty) ...[
          Text('Recently saved', style: theme.textTheme.titleSmall),
          const SizedBox(height: 4),
          for (final f in p.recent)
            ListTile(
              dense: true,
              contentPadding: EdgeInsets.zero,
              leading: Icon(f.isPage ? Icons.article_outlined : Icons.insert_drive_file_outlined,
                  color: f.isPage ? scheme.primary : scheme.onSurfaceVariant),
              title: Text(f.url, maxLines: 1, overflow: TextOverflow.ellipsis),
              subtitle: Text(f.localPath, maxLines: 1, overflow: TextOverflow.ellipsis),
              trailing: Text(formatBytes(f.size)),
              onTap: () => core.revealPath(path: '${project.folder}$sep${f.localPath.replaceAll('/', sep)}'),
            ),
          const SizedBox(height: 12),
        ],
        Text('About this copy', style: theme.textTheme.titleSmall),
        const SizedBox(height: 8),
        Text(preview.description),
        const SizedBox(height: 12),
        _InfoRow(label: 'Speed', value: switch (project.settings.speed) {
          SpeedMode.gentle => 'Gentle',
          SpeedMode.normal => 'Normal',
          SpeedMode.fast => 'Fast',
        }),
        _InfoRow(label: 'robots.txt', value: project.settings.obeyRobots ? 'Followed' : 'Ignored'),
        if (project.settings.rules.isNotEmpty) _InfoRow(label: 'Your rules', value: project.settings.rules.join('   ')),
        _InfoRow(label: 'Folder', value: project.folder),
        _InfoRow(label: 'Created', value: formatWhen(project.createdAt)),
        if (project.lastRunAt != null) _InfoRow(label: 'Last run', value: formatWhen(project.lastRunAt)),
        const SizedBox(height: 16),
        Text(
          'Open copy shows the saved site in your browser, served from this computer so modern sites work as they did online. '
          'You can also open index.html in the folder directly.',
          style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
        ),
      ],
    );
  }
}

class _InfoRow extends StatelessWidget {
  const _InfoRow({required this.label, required this.value});

  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 3),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(width: 110, child: Text(label, style: TextStyle(color: scheme.onSurfaceVariant))),
          Expanded(child: SelectableText(value)),
        ],
      ),
    );
  }
}

class _ProblemsTab extends StatelessWidget {
  const _ProblemsTab({required this.state, required this.project, required this.details});

  final AppState state;
  final ProjectInfo project;
  final ProjectDetails? details;

  @override
  Widget build(BuildContext context) {
    final d = details;
    if (d == null) return const Center(child: CircularProgressIndicator());
    if (d.problems.isEmpty) {
      return const _Empty(icon: Icons.check_circle_outline, text: 'No problems. Everything the copy tried to save was saved.');
    }
    final running = state.isRunning(project);
    final needsSignIn = d.problems.any((p) => p.reason.contains('(401)') || p.reason.contains('(403)'));
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (needsSignIn && state.browser != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(28, 12, 28, 0),
            child: _Banner(
              icon: Icons.lock_outline,
              text: project.signedIn
                  ? 'Some pages still refused access. The sign-in may have ended: sign in again, then Try again.'
                  : 'Some pages need you to be signed in. Sign in once and Sitestow copies them like the rest.',
              action: project.signedIn ? 'Sign in again' : 'Sign in…',
              onAction: running ? null : () => showSignInDialog(context, state, project),
            ),
          ),
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 12, 28, 4),
          child: Row(
            children: [
              const Expanded(
                child: Text('These couldn’t be copied. Links to them in the copy point at the live site.'),
              ),
              const SizedBox(width: 12),
              OutlinedButton.icon(
                onPressed: running ? null : () => state.retryFailed(project.id),
                icon: const Icon(Icons.refresh),
                label: const Text('Try again'),
              ),
            ],
          ),
        ),
        Expanded(
          child: ListView.builder(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            itemCount: d.problems.length,
            itemBuilder: (context, i) {
              final p = d.problems[i];
              return ListTile(
                dense: true,
                leading: Icon(Icons.error_outline, color: Theme.of(context).colorScheme.error),
                title: Text(p.url, maxLines: 1, overflow: TextOverflow.ellipsis),
                subtitle: Text(p.foundOn == null ? p.reason : '${p.reason} · linked from ${p.foundOn}',
                    maxLines: 2, overflow: TextOverflow.ellipsis),
                trailing: IconButton(
                  tooltip: 'Open on the live site',
                  icon: const Icon(Icons.open_in_new, size: 18),
                  onPressed: () => core.openUrl(url: p.url),
                ),
              );
            },
          ),
        ),
      ],
    );
  }
}

class _SkippedTab extends StatelessWidget {
  const _SkippedTab({required this.state, required this.project, required this.details});

  final AppState state;
  final ProjectInfo project;
  final ProjectDetails? details;

  @override
  Widget build(BuildContext context) {
    final d = details;
    if (d == null) return const Center(child: CircularProgressIndicator());
    if (d.skipped.isEmpty) {
      return const _Empty(icon: Icons.done_all, text: 'Nothing was skipped.');
    }
    final theme = Theme.of(context);
    return ListView(
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 16),
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 8),
          child: Row(
            children: [
              const Expanded(
                child: Text(
                    'Left out by the copy’s settings. Change the settings to include more: only what the new settings add is fetched.'),
              ),
              const SizedBox(width: 12),
              OutlinedButton.icon(
                onPressed: state.isRunning(project) ? null : () => showCopyForm(context, state, project: project),
                icon: const Icon(Icons.tune),
                label: const Text('Settings'),
              ),
            ],
          ),
        ),
        for (final g in d.skipped)
          Card(
            elevation: 0,
            color: theme.colorScheme.surfaceContainerHighest.withValues(alpha: 0.4),
            child: ExpansionTile(
              shape: const Border(),
              title: Text(g.reason),
              trailing: Text(formatCount(g.count), style: theme.textTheme.titleMedium),
              childrenPadding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
              expandedCrossAxisAlignment: CrossAxisAlignment.start,
              children: [
                for (final e in g.examples)
                  Container(
                    alignment: Alignment.centerLeft,
                    padding: const EdgeInsets.symmetric(vertical: 2),
                    child: InkWell(
                      onTap: () => core.openUrl(url: e),
                      child: Text(e, maxLines: 1, overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.primary)),
                    ),
                  ),
                if (g.count > g.examples.length)
                  Text('…and ${formatCount(g.count - g.examples.length)} more', style: theme.textTheme.bodySmall),
              ],
            ),
          ),
      ],
    );
  }
}

class _ChangesTab extends StatelessWidget {
  const _ChangesTab({required this.project, required this.details});

  final ProjectInfo project;
  final ProjectDetails? details;

  @override
  Widget build(BuildContext context) {
    final d = details;
    if (d == null) return const Center(child: CircularProgressIndicator());
    final c = d.changes;
    if (c == null) {
      return const _Empty(
        icon: Icons.sync,
        text: 'Update checks the site for new, changed and removed pages and fetches only what changed.\n'
            'The result shows here, and for changed pages you can see exactly which words changed.',
      );
    }
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    Widget header(String title, int n, IconData icon, Color color) => Padding(
          padding: const EdgeInsets.only(top: 16, bottom: 4),
          child: Row(children: [
            Icon(icon, size: 18, color: color),
            const SizedBox(width: 8),
            Text('$title: ${formatCount(n)}', style: theme.textTheme.titleSmall),
          ]),
        );
    Widget plain(String url) => Padding(
          padding: const EdgeInsets.only(left: 26, top: 2),
          child: InkWell(
            onTap: () => core.openSavedUrl(id: project.id, url: url, oldVersion: false),
            child: Text(url, maxLines: 1, overflow: TextOverflow.ellipsis, style: theme.textTheme.bodySmall),
          ),
        );

    return ListView(
      padding: const EdgeInsets.fromLTRB(28, 16, 28, 24),
      children: [
        Text(
          'Last update${c.when == null ? '' : ' (${formatWhen(c.when)})'}: ${formatCount(c.unchanged)} unchanged',
          style: theme.textTheme.bodyMedium,
        ),
        header('Changed', c.changed, Icons.edit_outlined, scheme.primary),
        for (final f in c.changedFiles)
          Padding(
            padding: const EdgeInsets.only(left: 26),
            child: Row(
              children: [
                Icon(f.isPage ? Icons.article_outlined : Icons.insert_drive_file_outlined,
                    size: 16, color: scheme.onSurfaceVariant),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(f.url, maxLines: 1, overflow: TextOverflow.ellipsis, style: theme.textTheme.bodySmall),
                ),
                if (f.isPage && f.hasOldVersion)
                  TextButton(
                    style: TextButton.styleFrom(visualDensity: VisualDensity.compact),
                    onPressed: () => showPageDiff(context, project, f.url),
                    child: const Text('What changed'),
                  ),
                if (f.hasOldVersion)
                  TextButton(
                    style: TextButton.styleFrom(visualDensity: VisualDensity.compact),
                    onPressed: () => core.openSavedUrl(id: project.id, url: f.url, oldVersion: true),
                    child: const Text('Before'),
                  ),
                TextButton(
                  style: TextButton.styleFrom(visualDensity: VisualDensity.compact),
                  onPressed: () => core.openSavedUrl(id: project.id, url: f.url, oldVersion: false),
                  child: const Text('Now'),
                ),
              ],
            ),
          ),
        if (c.changed > c.changedFiles.length)
          Padding(
            padding: const EdgeInsets.only(left: 26, top: 2),
            child: Text('…and ${formatCount(c.changed - c.changedFiles.length)} more', style: theme.textTheme.bodySmall),
          ),
        header('New', c.added, Icons.add_circle_outline, Colors.green.shade600),
        for (final u in c.addedExamples) plain(u),
        header('Gone from the site (the earlier copy is kept)', c.gone, Icons.remove_circle_outline, scheme.error),
        for (final u in c.goneExamples) plain(u),
        if (!project.settings.keepVersions)
          Padding(
            padding: const EdgeInsets.only(top: 20),
            child: Text(
              'Earlier versions aren’t kept for this copy. Turn on “Keep earlier versions” in Settings to compare pages after the next update.',
              style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
            ),
          ),
      ],
    );
  }
}
