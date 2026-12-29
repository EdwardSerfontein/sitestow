import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../app_state.dart';
import '../format.dart';
import '../rust/api/types.dart';
import 'copy_form.dart';
import 'project_view.dart';
import 'reading/reading_dialogs.dart';
import 'reading/reading_page.dart';
import 'search_view.dart';
import 'settings_dialog.dart';

class HomePage extends StatelessWidget {
  const HomePage({super.key, required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) {
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.keyN, control: true): () => state.readingMode
            ? showSaveArticleDialog(context, state.reading)
            : showCopyForm(context, state),
      },
      child: Focus(
        autofocus: true,
        child: Scaffold(
          body: ListenableBuilder(
            listenable: Listenable.merge([state, state.reading]),
            builder: (context, _) {
              final selected = state.selected;
              return Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  SizedBox(width: 330, child: _Sidebar(state: state)),
                  const VerticalDivider(width: 1),
                  Expanded(
                    child: state.readingMode
                        ? ReadingMain(reading: state.reading)
                        : state.searchQuery.trim().isNotEmpty
                        ? SearchResultsView(state: state)
                        : selected == null
                            ? _Welcome(state: state)
                            : ProjectView(key: ValueKey(selected.id), state: state, project: selected),
                  ),
                ],
              );
            },
          ),
        ),
      ),
    );
  }
}

class _Sidebar extends StatefulWidget {
  const _Sidebar({required this.state});

  final AppState state;

  @override
  State<_Sidebar> createState() => _SidebarState();
}

class _SidebarState extends State<_Sidebar> {
  final _search = TextEditingController();
  final _readSearch = TextEditingController();

  AppState get state => widget.state;

  @override
  void dispose() {
    _search.dispose();
    _readSearch.dispose();
    super.dispose();
  }

  InputDecoration _searchDecoration(ColorScheme scheme, String hint, TextEditingController c, VoidCallback onClear) =>
      InputDecoration(
        hintText: hint,
        prefixIcon: const Icon(Icons.search),
        isDense: true,
        filled: true,
        fillColor: scheme.surfaceContainerHighest.withValues(alpha: 0.6),
        border: OutlineInputBorder(borderRadius: BorderRadius.circular(24), borderSide: BorderSide.none),
        suffixIcon: c.text.isEmpty
            ? null
            : IconButton(
                tooltip: 'Clear',
                icon: const Icon(Icons.close),
                onPressed: () {
                  c.clear();
                  onClear();
                },
              ),
      );

  @override
  Widget build(BuildContext context) {
    // Selecting a copy ends a search; keep the box in step.
    if (state.searchQuery.isEmpty && _search.text.isNotEmpty) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && state.searchQuery.isEmpty) setState(_search.clear);
      });
    }
    if (state.reading.query.isEmpty && _readSearch.text.isNotEmpty) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && state.reading.query.isEmpty) setState(_readSearch.clear);
      });
    }
    final reading = state.readingMode;
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return Container(
      color: scheme.surfaceContainerLow,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(20, 20, 12, 12),
            child: Row(
              children: [
                Icon(Icons.inventory_2_outlined, color: scheme.primary),
                const SizedBox(width: 10),
                Text('Sitestow', style: theme.textTheme.titleLarge),
                const Spacer(),
                IconButton(
                  tooltip: 'Settings',
                  icon: const Icon(Icons.settings_outlined),
                  onPressed: () => showSettingsDialog(context, state),
                ),
              ],
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
            child: SegmentedButton<bool>(
              showSelectedIcon: false,
              segments: const [
                ButtonSegment(value: false, icon: Icon(Icons.public), label: Text('Websites')),
                ButtonSegment(value: true, icon: Icon(Icons.chrome_reader_mode_outlined), label: Text('Reading list')),
              ],
              selected: {reading},
              onSelectionChanged: (s) => state.setReadingMode(s.first),
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
            child: FilledButton.icon(
              style: FilledButton.styleFrom(minimumSize: const Size.fromHeight(46)),
              onPressed: () => reading ? showSaveArticleDialog(context, state.reading) : showCopyForm(context, state),
              icon: const Icon(Icons.add),
              label: Text(reading ? 'Save an article' : 'New copy'),
            ),
          ),
          if (state.clipboardOffer != null) _ClipboardOffer(state: state),
          if (reading) ...[
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
              child: TextField(
                controller: _readSearch,
                decoration: _searchDecoration(scheme, 'Search the reading list', _readSearch, () => state.reading.search('')),
                onChanged: (q) {
                  setState(() {});
                  state.reading.search(q);
                },
              ),
            ),
            Expanded(child: ReadingNav(reading: state.reading)),
          ] else ...[
            if (state.projects.isNotEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
                child: TextField(
                  controller: _search,
                  decoration: _searchDecoration(scheme, 'Search all copies and articles', _search, () => state.search('')),
                  onChanged: (q) {
                    setState(() {});
                    state.search(q);
                  },
                ),
              ),
            Expanded(
              child: state.projects.isEmpty
                  ? Padding(
                      padding: const EdgeInsets.all(24),
                      child: Text('Your website copies will be listed here.',
                          textAlign: TextAlign.center, style: TextStyle(color: scheme.onSurfaceVariant)),
                    )
                  : ListView.builder(
                      padding: const EdgeInsets.fromLTRB(8, 0, 8, 12),
                      itemCount: state.projects.length,
                      itemBuilder: (context, i) => _ProjectTile(state: state, project: state.projects[i]),
                    ),
            ),
          ],
        ],
      ),
    );
  }
}

class _ClipboardOffer extends StatelessWidget {
  const _ClipboardOffer({required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final url = state.clipboardOffer!;
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
      child: Container(
        padding: const EdgeInsets.fromLTRB(12, 10, 4, 6),
        decoration: BoxDecoration(color: scheme.tertiaryContainer, borderRadius: BorderRadius.circular(14)),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(children: [
              Icon(Icons.content_paste, size: 16, color: scheme.onTertiaryContainer),
              const SizedBox(width: 6),
              Text('Web address copied', style: theme.textTheme.labelLarge?.copyWith(color: scheme.onTertiaryContainer)),
            ]),
            const SizedBox(height: 4),
            Text(url,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: theme.textTheme.bodySmall?.copyWith(color: scheme.onTertiaryContainer)),
            Wrap(
              alignment: WrapAlignment.end,
              children: [
                TextButton(onPressed: state.dismissClipboardOffer, child: const Text('No thanks')),
                TextButton(
                  onPressed: () {
                    state.dismissClipboardOffer();
                    showCopyForm(context, state, initialUrl: url);
                  },
                  child: const Text('Copy the site'),
                ),
                TextButton(
                  onPressed: () async {
                    state.dismissClipboardOffer();
                    final messenger = ScaffoldMessenger.of(context);
                    try {
                      final r = await state.reading.save(url, const []);
                      messenger.showSnackBar(SnackBar(
                        content: Text(r.isNew ? 'Saving the article to your reading list…' : 'Already in your reading list'),
                        persist: false,
                        action: SnackBarAction(
                          label: 'Open',
                          onPressed: () {
                            state.setReadingMode(true);
                            state.reading.open(r.article.id);
                          },
                        ),
                      ));
                    } catch (e) {
                      messenger.showSnackBar(SnackBar(content: Text('$e')));
                    }
                  },
                  child: const Text('Save article'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

class _ProjectTile extends StatelessWidget {
  const _ProjectTile({required this.state, required this.project});

  final AppState state;
  final ProjectInfo project;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final live = state.progress[project.id];
    final st = state.stateOf(project);
    final running = isBusy(st);
    final selected = state.selectedId == project.id;

    String line;
    if (running && live != null) {
      line = st == ProjectState.building
          ? 'Linking pages…'
          : '${plural(live.pages, 'page')} · ${formatSpeed(live.speedBps)}';
    } else {
      final when = formatWhen(project.lastRunAt);
      line = switch (st) {
        ProjectState.notStarted => 'Not started',
        ProjectState.stopped => 'Paused · ${plural(project.pages, 'page')}',
        ProjectState.failed => 'Failed',
        _ => '${plural(project.pages, 'page')} · ${formatBytes(project.bytes)}${when.isEmpty ? '' : ' · $when'}',
      };
    }
    double? fraction;
    if (running && live != null && live.files + live.queued > 0) {
      fraction = live.files / (live.files + live.queued);
    }

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2),
      child: Material(
        color: selected ? scheme.secondaryContainer : Colors.transparent,
        borderRadius: BorderRadius.circular(14),
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: () => state.select(project.id),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
            child: Row(
              children: [
                SiteIcon(project: project, size: 38),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(project.name, maxLines: 1, overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.titleSmall),
                      const SizedBox(height: 2),
                      Text(line, maxLines: 1, overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.bodySmall?.copyWith(
                              color: st == ProjectState.failed ? scheme.error : scheme.onSurfaceVariant)),
                      if (running) ...[
                        const SizedBox(height: 6),
                        LinearProgressIndicator(value: fraction, minHeight: 3),
                      ],
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _Welcome extends StatefulWidget {
  const _Welcome({required this.state});

  final AppState state;

  @override
  State<_Welcome> createState() => _WelcomeState();
}

class _WelcomeState extends State<_Welcome> {
  final _url = TextEditingController();

  @override
  void dispose() {
    _url.dispose();
    super.dispose();
  }

  void _go() => showCopyForm(context, widget.state, initialUrl: _url.text.trim());

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 560),
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(Icons.travel_explore, size: 64, color: scheme.primary),
              const SizedBox(height: 16),
              Text('Copy a website to read offline', style: theme.textTheme.headlineSmall, textAlign: TextAlign.center),
              const SizedBox(height: 8),
              Text(
                'Sitestow saves a site’s pages, images and styles to your computer and links them together, '
                'so you can browse it without an internet connection, keep an archive, or update it later.',
                textAlign: TextAlign.center,
                style: TextStyle(color: scheme.onSurfaceVariant),
              ),
              const SizedBox(height: 24),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: _url,
                      decoration: const InputDecoration(
                        hintText: 'https://example.com',
                        prefixIcon: Icon(Icons.language),
                        border: OutlineInputBorder(),
                      ),
                      onSubmitted: (_) => _go(),
                    ),
                  ),
                  const SizedBox(width: 12),
                  FilledButton(
                    style: FilledButton.styleFrom(minimumSize: const Size(0, 54)),
                    onPressed: _go,
                    child: const Text('Next'),
                  ),
                ],
              ),
              const SizedBox(height: 16),
              Text(
                'Copy only sites you have the right to copy, and keep the speed gentle on small sites.',
                textAlign: TextAlign.center,
                style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
