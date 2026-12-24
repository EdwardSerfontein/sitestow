import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../app_state.dart';
import '../format.dart';
import '../rust/api/app.dart' as core;
import '../rust/api/types.dart';

const _markStart = '\uE000';
const _markEnd = '\uE001';

/// A search snippet with the matched words highlighted.
class Snippet extends StatelessWidget {
  const Snippet({super.key, required this.text, this.maxLines = 3});

  final String text;
  final int maxLines;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final spans = <TextSpan>[];
    var rest = text;
    while (rest.isNotEmpty) {
      final s = rest.indexOf(_markStart);
      if (s < 0) {
        spans.add(TextSpan(text: rest));
        break;
      }
      if (s > 0) spans.add(TextSpan(text: rest.substring(0, s)));
      final e = rest.indexOf(_markEnd, s);
      final end = e < 0 ? rest.length : e;
      spans.add(TextSpan(
        text: rest.substring(s + 1, end),
        style: TextStyle(
          fontWeight: FontWeight.w600,
          color: scheme.onTertiaryContainer,
          backgroundColor: scheme.tertiaryContainer,
        ),
      ));
      rest = e < 0 ? '' : rest.substring(e + 1);
    }
    return Text.rich(
      TextSpan(children: spans),
      maxLines: maxLines,
      overflow: TextOverflow.ellipsis,
      style: theme.textTheme.bodyMedium?.copyWith(color: scheme.onSurfaceVariant),
    );
  }
}

Future<void> _open(BuildContext context, SearchHit h) async {
  try {
    await core.openSavedPage(id: h.projectId, localPath: h.localPath);
  } catch (e) {
    if (context.mounted) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
    }
  }
}

class _HitTile extends StatelessWidget {
  const _HitTile({required this.hit, this.showProject = true});

  final SearchHit hit;
  final bool showProject;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return InkWell(
      borderRadius: BorderRadius.circular(12),
      onTap: () => _open(context, hit),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    hit.title.isEmpty ? hit.url : hit.title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.titleSmall?.copyWith(color: scheme.primary),
                  ),
                ),
                if (showProject) ...[
                  const SizedBox(width: 8),
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                    decoration: BoxDecoration(
                      color: scheme.secondaryContainer,
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Text(hit.projectName,
                        style: theme.textTheme.labelSmall?.copyWith(color: scheme.onSecondaryContainer)),
                  ),
                ],
              ],
            ),
            const SizedBox(height: 2),
            Text(hit.url,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: theme.textTheme.bodySmall?.copyWith(color: scheme.outline)),
            if (hit.snippet.trim().isNotEmpty) ...[
              const SizedBox(height: 4),
              Snippet(text: hit.snippet, maxLines: 2),
            ],
          ],
        ),
      ),
    );
  }
}

/// Results of searching every copy, shown in place of a project.
class SearchResultsView extends StatelessWidget {
  const SearchResultsView({super.key, required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final hits = state.searchResults;
    final articles = state.articleResults ?? const <Article>[];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 24, 28, 4),
          child: Row(
            children: [
              Icon(Icons.manage_search, color: scheme.primary),
              const SizedBox(width: 10),
              Expanded(
                child: Text('Search your copies', style: theme.textTheme.headlineSmall),
              ),
              if (state.searching) const SizedBox(width: 20, height: 20, child: CircularProgressIndicator(strokeWidth: 2)),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 0, 28, 8),
          child: Text(
            hits == null
                ? 'Looking for “${state.searchQuery}”…'
                : hits.isEmpty && articles.isEmpty
                    ? 'No saved page or article mentions “${state.searchQuery}”.'
                    : hits.isEmpty
                    ? '${plural(articles.length, 'article')} mention “${state.searchQuery}”.'
                    : '${plural(hits.length, 'page')}${hits.length >= 200 ? ' (the best 200)' : ''} mention “${state.searchQuery}”. Click one to open it from the copy.',
            style: TextStyle(color: scheme.onSurfaceVariant),
          ),
        ),
        const Divider(height: 1),
        Expanded(
          child: hits == null
              ? const SizedBox.shrink()
              : ListView(
                  padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
                  children: [
                    if (articles.isNotEmpty) ...[
                      Padding(
                        padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
                        child: Text('In your reading list (${articles.length})',
                            style: theme.textTheme.titleSmall?.copyWith(color: scheme.onSurfaceVariant)),
                      ),
                      for (final a in articles.take(20))
                        InkWell(
                          borderRadius: BorderRadius.circular(12),
                          onTap: () {
                            state.setReadingMode(true);
                            state.reading.open(a.id);
                          },
                          child: Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Row(children: [
                                  Icon(Icons.chrome_reader_mode_outlined, size: 16, color: scheme.primary),
                                  const SizedBox(width: 6),
                                  Expanded(
                                    child: Text(a.title, maxLines: 1, overflow: TextOverflow.ellipsis,
                                        style: theme.textTheme.titleSmall?.copyWith(color: scheme.primary)),
                                  ),
                                ]),
                                const SizedBox(height: 2),
                                Text(a.site, style: theme.textTheme.bodySmall?.copyWith(color: scheme.outline)),
                                if (a.snippet.trim().isNotEmpty) ...[
                                  const SizedBox(height: 4),
                                  Snippet(text: a.snippet, maxLines: 2),
                                ],
                              ],
                            ),
                          ),
                        ),
                      if (hits.isNotEmpty)
                        Padding(
                          padding: const EdgeInsets.fromLTRB(12, 16, 12, 4),
                          child: Text('In your website copies (${hits.length})',
                              style: theme.textTheme.titleSmall?.copyWith(color: scheme.onSurfaceVariant)),
                        ),
                    ],
                    for (final h in hits) _HitTile(hit: h),
                  ],
                ),
        ),
      ],
    );
  }
}

/// A copy's pages, by title, with a search box.
class PagesTab extends StatefulWidget {
  const PagesTab({super.key, required this.project, required this.running});

  final ProjectInfo project;
  final bool running;

  @override
  State<PagesTab> createState() => _PagesTabState();
}

class _PagesTabState extends State<PagesTab> {
  final _query = TextEditingController();
  List<SearchHit>? _hits;
  String? _error;
  Timer? _debounce;
  int _seq = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(PagesTab old) {
    super.didUpdateWidget(old);
    // A copy that just finished has a fresh index.
    if (old.running && !widget.running) _load();
  }

  @override
  void dispose() {
    _query.dispose();
    _debounce?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    final seq = ++_seq;
    try {
      final hits = await core.searchCopies(query: _query.text, projectId: widget.project.id, limit: 500);
      if (!mounted || seq != _seq) return;
      setState(() {
        _hits = hits;
        _error = null;
      });
    } catch (e) {
      if (!mounted || seq != _seq) return;
      setState(() => _error = '$e');
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final hits = _hits;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 12, 28, 8),
          child: TextField(
            controller: _query,
            decoration: InputDecoration(
              hintText: 'Search the words of this copy’s pages',
              prefixIcon: const Icon(Icons.search),
              border: const OutlineInputBorder(),
              isDense: true,
              suffixIcon: _query.text.isEmpty
                  ? null
                  : IconButton(
                      icon: const Icon(Icons.clear),
                      onPressed: () {
                        _query.clear();
                        _load();
                      },
                    ),
            ),
            onChanged: (_) {
              setState(() {});
              _debounce?.cancel();
              _debounce = Timer(const Duration(milliseconds: 200), _load);
            },
          ),
        ),
        if (_error != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 28),
            child: Text(_error!, style: TextStyle(color: scheme.error)),
          ),
        Expanded(
          child: hits == null
              ? const Center(child: CircularProgressIndicator())
              : hits.isEmpty
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(32),
                        child: Text(
                          _query.text.isEmpty
                              ? 'No pages saved yet.'
                              : 'No page of this copy mentions “${_query.text}”.',
                          style: TextStyle(color: scheme.onSurfaceVariant),
                        ),
                      ),
                    )
                  : ListView.builder(
                      padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
                      itemCount: hits.length,
                      itemBuilder: (context, i) => _HitTile(hit: hits[i], showProject: false),
                    ),
        ),
      ],
    );
  }
}
