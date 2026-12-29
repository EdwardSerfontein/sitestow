import 'dart:async';
import 'dart:io';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart' show Int64List;

import 'package:material_ui/material_ui.dart';

import '../../format.dart';
import '../../reading_state.dart';
import '../../rust/api/app.dart' as core;
import '../../rust/api/types.dart';
import '../search_view.dart' show Snippet;
import 'feeds_dialog.dart';
import 'reader_view.dart';
import 'reading_dialogs.dart';

/// The reading list's part of the sidebar: views and tags.
class ReadingNav extends StatelessWidget {
  const ReadingNav({super.key, required this.reading});

  final ReadingState reading;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final c = reading.counts;
    final searching = reading.query.trim().isNotEmpty;
    Widget item(IconData icon, String label, int? count, bool selected, VoidCallback onTap) => Padding(
          padding: const EdgeInsets.symmetric(vertical: 1),
          child: Material(
            color: selected ? scheme.secondaryContainer : Colors.transparent,
            borderRadius: BorderRadius.circular(12),
            child: InkWell(
              borderRadius: BorderRadius.circular(12),
              onTap: onTap,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                child: Row(
                  children: [
                    Icon(icon, size: 20, color: selected ? scheme.onSecondaryContainer : scheme.onSurfaceVariant),
                    const SizedBox(width: 12),
                    Expanded(child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis)),
                    if (count != null && count > 0)
                      Text(formatCount(count), style: theme.textTheme.labelMedium?.copyWith(color: scheme.onSurfaceVariant)),
                  ],
                ),
              ),
            ),
          ),
        );
    final normal = !searching && !reading.showHighlights && reading.tag == null;
    return ListView(
      padding: const EdgeInsets.fromLTRB(8, 0, 8, 12),
      children: [
        item(Icons.inbox_outlined, 'Unread', c?.unread, normal && reading.view == ReadingView.unread,
            () => reading.setView(ReadingView.unread)),
        item(Icons.star_border, 'Favourites', c?.favourites, normal && reading.view == ReadingView.favourites,
            () => reading.setView(ReadingView.favourites)),
        item(Icons.archive_outlined, 'Archive', c?.archived, normal && reading.view == ReadingView.archive,
            () => reading.setView(ReadingView.archive)),
        item(Icons.notes, 'All articles', c?.all, normal && reading.view == ReadingView.all,
            () => reading.setView(ReadingView.all)),
        item(Icons.format_quote_outlined, 'Highlights', c?.highlights, !searching && reading.showHighlights,
            reading.openHighlights),
        item(Icons.rss_feed, 'Feeds…', null, false, () => showFeedsDialog(context, reading)),
        if (c != null && c.tags.isNotEmpty) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 16, 12, 6),
            child: Text('Tags', style: theme.textTheme.labelLarge?.copyWith(color: scheme.onSurfaceVariant)),
          ),
          for (final t in c.tags)
            GestureDetector(
              onSecondaryTapUp: (d) => _tagMenu(context, t.tag, d.globalPosition),
              child: item(Icons.sell_outlined, t.tag, t.count,
                  !searching && !reading.showHighlights && reading.tag?.toLowerCase() == t.tag.toLowerCase(),
                  () => reading.setTag(t.tag)),
            ),
        ],
        if (c != null && c.saving > 0)
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 16, 12, 0),
            child: Row(
              children: [
                const SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2)),
                const SizedBox(width: 10),
                Text('Saving ${plural(c.saving, 'article')}…', style: theme.textTheme.bodySmall),
              ],
            ),
          ),
      ],
    );
  }

  Future<void> _tagMenu(BuildContext context, String tag, Offset at) async {
    final v = await showMenu<String>(
      context: context,
      position: RelativeRect.fromLTRB(at.dx, at.dy, at.dx, at.dy),
      items: const [PopupMenuItem(value: 'rename', child: Text('Rename tag…'))],
    );
    if (v != 'rename' || !context.mounted) return;
    final input = TextEditingController(text: tag);
    final to = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Rename tag'),
        content: TextField(controller: input, autofocus: true, onSubmitted: (v) => Navigator.pop(context, v)),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(context, input.text), child: const Text('Rename')),
        ],
      ),
    );
    if (to == null || to.trim().isEmpty) return;
    await core.renameTag(from: tag, to: to.trim());
    reading.setTag(to.trim());
  }
}

/// The main pane in reading-list mode: the reader, the highlights, or a list.
class ReadingMain extends StatelessWidget {
  const ReadingMain({super.key, required this.reading});

  final ReadingState reading;

  @override
  Widget build(BuildContext context) {
    final open = reading.openId;
    if (open != null) return ReaderView(key: ValueKey((open, reading.openSeq)), reading: reading, articleId: open);
    if (reading.showHighlights && reading.query.trim().isEmpty) return HighlightsPage(reading: reading);
    return ArticleList(reading: reading);
  }
}

class ArticleList extends StatelessWidget {
  const ArticleList({super.key, required this.reading});

  final ReadingState reading;

  Future<void> _menu(BuildContext context, String v) async {
    final messenger = ScaffoldMessenger.of(context);
    try {
      switch (v) {
        case 'import':
          final s = await core.importReadingList();
          if (s != null) {
            await reading.refresh();
            messenger.showSnackBar(SnackBar(
              content: Text('Found ${plural(s.found, 'link')}: ${s.added} added'
                  '${s.alreadySaved > 0 ? ', ${s.alreadySaved} already saved' : ''}. '
                  'The articles are being saved in the background.'),
            ));
          }
        case 'browser':
          if (context.mounted) await showBrowserSavingDialog(context);
        case 'feeds':
          if (context.mounted) await showFeedsDialog(context, reading);
        case 'signin':
          if (context.mounted) await showReadingSignInDialog(context);
        case 'epub':
          final ready = reading.articles.where((a) => a.state == ArticleState.ready && a.filePath == null).toList();
          if (ready.isEmpty) {
            messenger.showSnackBar(const SnackBar(content: Text('No saved articles in this list to put in a book')));
            return;
          }
          final title = 'Reading list – ${reading.title} – ${formatWhen(DateTime.now().millisecondsSinceEpoch ~/ 1000).replaceAll('today at ', '')}';
          final path = await core.exportEpub(ids: Int64List.fromList(ready.take(200).map((a) => a.id).toList()), title: title);
          if (path != null) {
            messenger.showSnackBar(SnackBar(
              content: Text('Saved ${plural(ready.length.clamp(0, 200), 'article')} as an e-book'),
              persist: false,
              action: SnackBarAction(label: 'Show', onPressed: () => core.revealPath(path: path)),
            ));
          }
      }
    } catch (e) {
      messenger.showSnackBar(SnackBar(content: Text('$e')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final list = reading.articles;
    final searching = reading.query.trim().isNotEmpty;
    final minutes = list.fold<int>(0, (s, a) => s + a.minutes);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 22, 16, 4),
          child: Row(
            children: [
              Expanded(child: Text(reading.title, style: theme.textTheme.headlineSmall)),
              if (!searching)
                PopupMenuButton<ArticleSort>(
                  tooltip: 'Order',
                  initialValue: reading.sort,
                  onSelected: reading.setSort,
                  itemBuilder: (_) => const [
                    PopupMenuItem(value: ArticleSort.newest, child: Text('Newest first')),
                    PopupMenuItem(value: ArticleSort.oldest, child: Text('Oldest first')),
                    PopupMenuItem(value: ArticleSort.shortest, child: Text('Quickest reads first')),
                    PopupMenuItem(value: ArticleSort.longest, child: Text('Longest reads first')),
                  ],
                  child: Padding(
                    padding: const EdgeInsets.all(8),
                    child: Row(children: [
                      const Icon(Icons.sort, size: 20),
                      const SizedBox(width: 6),
                      Text(switch (reading.sort) {
                        ArticleSort.newest => 'Newest',
                        ArticleSort.oldest => 'Oldest',
                        ArticleSort.shortest => 'Quickest',
                        ArticleSort.longest => 'Longest',
                      }),
                    ]),
                  ),
                ),
              PopupMenuButton<String>(
                tooltip: 'More',
                onSelected: (v) => _menu(context, v),
                itemBuilder: (_) => [
                  const PopupMenuItem(value: 'browser', child: ListTile(leading: Icon(Icons.bookmark_add_outlined), title: Text('Save from your browser…'))),
                  const PopupMenuItem(value: 'feeds', child: ListTile(leading: Icon(Icons.rss_feed), title: Text('Follow a site\'s feed…'))),
                  const PopupMenuItem(value: 'import', child: ListTile(leading: Icon(Icons.upload_file), title: Text('Import from Pocket, Instapaper…'))),
                  if (core.browserName() != null)
                    const PopupMenuItem(value: 'signin', child: ListTile(leading: Icon(Icons.login), title: Text('Sign in to a site…'))),
                  const PopupMenuItem(value: 'epub', child: ListTile(leading: Icon(Icons.menu_book_outlined), title: Text('Save this list as an e-book…'))),
                ],
              ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 0, 28, 10),
          child: Text(
            !reading.loaded
                ? ''
                : searching
                    ? (list.isEmpty ? 'No article mentions “${reading.query}”.' : '${plural(list.length, 'article')} mention “${reading.query}”.')
                    : list.isEmpty
                        ? ''
                        : '${plural(list.length, 'article')}${minutes > 0 ? ' · about ${_hours(minutes)} of reading' : ''}',
            style: TextStyle(color: scheme.onSurfaceVariant),
          ),
        ),
        const Divider(height: 1),
        Expanded(
          child: !reading.loaded
              ? const Center(child: CircularProgressIndicator())
              : list.isEmpty && !searching
                  ? _Empty(reading: reading)
                  : ListView.builder(
                      padding: const EdgeInsets.fromLTRB(16, 10, 16, 24),
                      itemCount: list.length,
                      itemBuilder: (context, i) => _ArticleTile(reading: reading, article: list[i], showSnippet: searching),
                    ),
        ),
      ],
    );
  }

  static String _hours(int minutes) => minutes < 60 ? '$minutes min' : '${minutes ~/ 60} h ${minutes % 60} min';
}

class _Empty extends StatelessWidget {
  const _Empty({required this.reading});

  final ReadingState reading;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final first = (reading.counts?.all ?? 0) == 0;
    final (icon, title, text) = first
        ? (
            Icons.chrome_reader_mode_outlined,
            'Save articles to read later',
            'Sitestow keeps the text and pictures of each article on this computer, without ads or clutter. '
                'Read them here, highlight what matters, search everything you’ve saved, or put them in an e-book.'
          )
        : switch (reading.view) {
            ReadingView.unread when reading.tag == null => (Icons.done_all, 'All read', 'Nothing waiting. Save something new, or look in the Archive.'),
            ReadingView.favourites => (Icons.star_border, 'No favourites yet', 'Click the star on an article to keep it here.'),
            ReadingView.archive => (Icons.archive_outlined, 'Nothing archived yet', 'Archive an article when you’ve finished it.'),
            _ => (Icons.inbox_outlined, 'Nothing here', ''),
          };
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 520),
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(icon, size: 56, color: scheme.primary),
              const SizedBox(height: 14),
              Text(title, style: theme.textTheme.titleLarge, textAlign: TextAlign.center),
              const SizedBox(height: 8),
              Text(text, textAlign: TextAlign.center, style: TextStyle(color: scheme.onSurfaceVariant)),
              if (first) ...[
                const SizedBox(height: 20),
                Wrap(
                  spacing: 10,
                  runSpacing: 10,
                  alignment: WrapAlignment.center,
                  children: [
                    FilledButton.icon(
                      onPressed: () => showSaveArticleDialog(context, reading),
                      icon: const Icon(Icons.add),
                      label: const Text('Save an article'),
                    ),
                    OutlinedButton.icon(
                      onPressed: () => showBrowserSavingDialog(context),
                      icon: const Icon(Icons.bookmark_add_outlined),
                      label: const Text('Save from your browser'),
                    ),
                    OutlinedButton.icon(
                      onPressed: () async {
                        final messenger = ScaffoldMessenger.of(context);
                        try {
                          final s = await core.importReadingList();
                          if (s != null) {
                            await reading.refresh();
                            messenger.showSnackBar(SnackBar(content: Text('${s.added} articles added; saving them now.')));
                          }
                        } catch (e) {
                          messenger.showSnackBar(SnackBar(content: Text('$e')));
                        }
                      },
                      icon: const Icon(Icons.upload_file),
                      label: const Text('Import from Pocket…'),
                    ),
                  ],
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _ArticleTile extends StatelessWidget {
  const _ArticleTile({required this.reading, required this.article, required this.showSnippet});

  final ReadingState reading;
  final Article article;
  final bool showSnippet;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final a = article;
    final info = <String>[
      if (a.site.isNotEmpty) a.site,
      if (a.state == ArticleState.ready && a.minutes > 0) '${a.minutes} min',
      if (a.filePath != null) 'File',
      formatWhen(a.addedAt),
    ].join(' · ');
    Widget thumb;
    if (a.coverPath != null && File(a.coverPath!).existsSync()) {
      thumb = Image.file(File(a.coverPath!), width: 92, height: 72, fit: BoxFit.cover, cacheWidth: 200,
          errorBuilder: (_, _, _) => _letter(context, a));
    } else {
      thumb = _letter(context, a);
    }
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 3),
      child: Material(
        color: Colors.transparent,
        borderRadius: BorderRadius.circular(14),
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: () => reading.open(a.id),
          onSecondaryTapUp: (d) => _menu(context, d.globalPosition),
          child: Padding(
            padding: const EdgeInsets.all(10),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                ClipRRect(borderRadius: BorderRadius.circular(10), child: SizedBox(width: 92, height: 72, child: thumb)),
                const SizedBox(width: 14),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(a.title, maxLines: 2, overflow: TextOverflow.ellipsis, style: theme.textTheme.titleMedium),
                      const SizedBox(height: 3),
                      Text(info, maxLines: 1, overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant)),
                      if (showSnippet && a.snippet.trim().isNotEmpty) ...[
                        const SizedBox(height: 4),
                        Snippet(text: a.snippet, maxLines: 2),
                      ] else if (a.state == ArticleState.ready && a.excerpt.isNotEmpty) ...[
                        const SizedBox(height: 4),
                        Text(a.excerpt, maxLines: 2, overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.bodyMedium?.copyWith(color: scheme.onSurfaceVariant)),
                      ],
                      if (a.state == ArticleState.saving) ...[
                        const SizedBox(height: 8),
                        const SizedBox(width: 160, child: LinearProgressIndicator(minHeight: 3)),
                      ],
                      if (a.state == ArticleState.failed) ...[
                        const SizedBox(height: 4),
                        Text(a.message, maxLines: 2, overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.bodySmall?.copyWith(color: scheme.error)),
                      ],
                      if (a.tags.isNotEmpty || a.highlights > 0 || (a.progress > 0.03 && a.progress < 0.97)) ...[
                        const SizedBox(height: 6),
                        Wrap(
                          spacing: 6,
                          runSpacing: 4,
                          crossAxisAlignment: WrapCrossAlignment.center,
                          children: [
                            if (a.progress > 0.03 && a.progress < 0.97)
                              SizedBox(
                                width: 60,
                                child: LinearProgressIndicator(value: a.progress, minHeight: 4, borderRadius: BorderRadius.circular(2)),
                              ),
                            if (a.highlights > 0)
                              Row(mainAxisSize: MainAxisSize.min, children: [
                                Icon(Icons.format_quote, size: 14, color: scheme.tertiary),
                                Text('${a.highlights}', style: theme.textTheme.labelSmall?.copyWith(color: scheme.tertiary)),
                              ]),
                            for (final t in a.tags)
                              Container(
                                padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1),
                                decoration: BoxDecoration(color: scheme.secondaryContainer, borderRadius: BorderRadius.circular(8)),
                                child: Text(t, style: theme.textTheme.labelSmall?.copyWith(color: scheme.onSecondaryContainer)),
                              ),
                          ],
                        ),
                      ],
                    ],
                  ),
                ),
                const SizedBox(width: 6),
                Column(
                  children: [
                    IconButton(
                      tooltip: a.favourite ? 'Remove from favourites' : 'Add to favourites',
                      visualDensity: VisualDensity.compact,
                      icon: Icon(a.favourite ? Icons.star : Icons.star_border, color: a.favourite ? scheme.tertiary : null),
                      onPressed: () => reading.setFavourite(a, !a.favourite),
                    ),
                    IconButton(
                      tooltip: a.archived ? 'Move back to Unread' : 'Archive',
                      visualDensity: VisualDensity.compact,
                      icon: Icon(a.archived ? Icons.unarchive_outlined : Icons.archive_outlined),
                      onPressed: () => reading.setArchived(a, !a.archived),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _letter(BuildContext context, Article a) {
    final scheme = Theme.of(context).colorScheme;
    final s = (a.site.isNotEmpty ? a.site : a.title).trim();
    return Container(
      color: scheme.primaryContainer,
      alignment: Alignment.center,
      child: a.filePath != null
          ? Icon(Icons.picture_as_pdf_outlined, color: scheme.onPrimaryContainer)
          : Text(s.isEmpty ? '?' : s.substring(0, 1).toUpperCase(),
              style: TextStyle(fontSize: 28, fontWeight: FontWeight.w600, color: scheme.onPrimaryContainer)),
    );
  }

  Future<void> _menu(BuildContext context, Offset at) async {
    final a = article;
    final v = await showMenu<String>(
      context: context,
      position: RelativeRect.fromLTRB(at.dx, at.dy, at.dx, at.dy),
      items: [
        const PopupMenuItem(value: 'open', child: Text('Open')),
        const PopupMenuItem(value: 'tags', child: Text('Tags…')),
        const PopupMenuItem(value: 'original', child: Text('Open the original')),
        const PopupMenuItem(value: 'resave', child: Text('Save again')),
        const PopupMenuDivider(),
        const PopupMenuItem(value: 'delete', child: Text('Delete')),
      ],
    );
    if (v == null || !context.mounted) return;
    switch (v) {
      case 'open':
        reading.open(a.id);
      case 'tags':
        final tags = await showTagsDialog(context, a.tags, reading.allTags);
        if (tags != null) await reading.setTags(a, tags);
      case 'original':
        await core.openUrl(url: a.url);
      case 'resave':
        await reading.resave(a);
      case 'delete':
        if (await confirmDeleteArticle(context, a)) await reading.delete(a);
    }
  }
}

/// Every highlight and note, newest first, with a search.
class HighlightsPage extends StatefulWidget {
  const HighlightsPage({super.key, required this.reading});

  final ReadingState reading;

  @override
  State<HighlightsPage> createState() => _HighlightsPageState();
}

class _HighlightsPageState extends State<HighlightsPage> {
  final _query = TextEditingController();
  List<HighlightEntry>? _list;
  Timer? _debounce;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _query.dispose();
    _debounce?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final l = await core.allHighlights(query: _query.text);
      if (mounted) setState(() => _list = l);
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final list = _list;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 22, 16, 8),
          child: Row(
            children: [
              Expanded(child: Text('Highlights', style: theme.textTheme.headlineSmall)),
              TextButton.icon(
                onPressed: list == null || list.isEmpty
                    ? null
                    : () async {
                        final messenger = ScaffoldMessenger.of(context);
                        final path = await core.exportHighlights();
                        if (path != null) messenger.showSnackBar(SnackBar(content: Text('Saved $path')));
                      },
                icon: const Icon(Icons.download),
                label: const Text('Export (Markdown)'),
              ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(28, 0, 28, 10),
          child: TextField(
            controller: _query,
            decoration: const InputDecoration(
              hintText: 'Search highlights and notes',
              prefixIcon: Icon(Icons.search),
              border: OutlineInputBorder(),
              isDense: true,
            ),
            onChanged: (_) {
              _debounce?.cancel();
              _debounce = Timer(const Duration(milliseconds: 200), _load);
            },
          ),
        ),
        const Divider(height: 1),
        Expanded(
          child: list == null
              ? const Center(child: CircularProgressIndicator())
              : list.isEmpty
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(32),
                        child: Text(
                          _query.text.isEmpty
                              ? 'No highlights yet. While reading, select text, right-click it and choose Highlight.'
                              : 'No highlight or note mentions “${_query.text}”.',
                          textAlign: TextAlign.center,
                          style: TextStyle(color: scheme.onSurfaceVariant),
                        ),
                      ),
                    )
                  : ListView.separated(
                      padding: const EdgeInsets.fromLTRB(28, 14, 28, 24),
                      itemCount: list.length,
                      separatorBuilder: (_, _) => const SizedBox(height: 14),
                      itemBuilder: (context, i) {
                        final e = list[i];
                        final h = e.highlight;
                        return InkWell(
                          borderRadius: BorderRadius.circular(10),
                          onTap: () => widget.reading.open(h.articleId, block: h.startBlock),
                          child: Container(
                            padding: const EdgeInsets.fromLTRB(14, 10, 12, 10),
                            decoration: BoxDecoration(
                              border: Border(left: BorderSide(color: highlightColors[h.color.clamp(0, 3)], width: 4)),
                            ),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(h.text, style: theme.textTheme.bodyLarge?.copyWith(fontFamily: 'Georgia', height: 1.45)),
                                if (h.note.isNotEmpty) ...[
                                  const SizedBox(height: 6),
                                  Text(h.note, style: theme.textTheme.bodyMedium?.copyWith(color: scheme.primary, fontStyle: FontStyle.italic)),
                                ],
                                const SizedBox(height: 6),
                                Text(
                                  '${e.articleTitle}${e.articleSite.isNotEmpty ? ' · ${e.articleSite}' : ''} · ${formatWhen(h.createdAt)}',
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
                                ),
                              ],
                            ),
                          ),
                        );
                      },
                    ),
        ),
      ],
    );
  }
}
