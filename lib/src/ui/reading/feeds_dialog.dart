import 'package:material_ui/material_ui.dart';

import '../../format.dart';
import '../../reading_state.dart';
import '../../rust/api/app.dart' as core;
import '../../rust/api/types.dart';

/// Follow blogs and news sites: their new articles are saved to the reading list by
/// themselves.
Future<void> showFeedsDialog(BuildContext context, ReadingState reading) =>
    showDialog<void>(context: context, builder: (_) => _FeedsDialog(reading: reading));

class _FeedsDialog extends StatefulWidget {
  const _FeedsDialog({required this.reading});

  final ReadingState reading;

  @override
  State<_FeedsDialog> createState() => _FeedsDialogState();
}

class _FeedsDialogState extends State<_FeedsDialog> {
  final _input = TextEditingController();
  List<FeedInfo>? _feeds;
  String? _error;
  String? _note;
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _input.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final f = await core.readingFeeds();
    if (mounted) setState(() => _feeds = f);
  }

  Future<void> _run(Future<String?> Function() job) async {
    setState(() {
      _busy = true;
      _error = null;
      _note = null;
    });
    try {
      final note = await job();
      await _load();
      await widget.reading.refresh();
      if (mounted) setState(() => _note = note);
    } catch (e) {
      if (mounted) setState(() => _error = e.toString().replaceFirst(RegExp(r'^AnyhowException\((.*)\)$', dotAll: true), r'$1'));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _follow() {
    final url = _input.text.trim();
    if (url.isEmpty) return;
    _run(() async {
      final f = await core.followFeed(url: url);
      _input.clear();
      return 'Following ${f.title}. Its newest articles are being saved; new ones will follow by themselves.';
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final feeds = _feeds;
    return AlertDialog(
      title: const Text('Feeds'),
      content: SizedBox(
        width: 640,
        height: 480,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              'Follow a blog, news site or newsletter: its new articles are saved to your reading list '
              'as they appear (checked every 3 hours while Sitestow is open), tagged with its name.',
              style: theme.textTheme.bodyMedium?.copyWith(color: scheme.onSurfaceVariant),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: _input,
              autofocus: true,
              enabled: !_busy,
              onSubmitted: (_) => _follow(),
              decoration: InputDecoration(
                labelText: 'Site or feed address',
                hintText: 'e.g. https://blog.rust-lang.org or a /feed address',
                border: const OutlineInputBorder(),
                prefixIcon: const Icon(Icons.rss_feed),
                suffixIcon: Padding(
                  padding: const EdgeInsets.all(6),
                  child: FilledButton(
                    onPressed: _busy ? null : _follow,
                    child: const Text('Follow'),
                  ),
                ),
              ),
            ),
            if (_busy) const Padding(padding: EdgeInsets.only(top: 8), child: LinearProgressIndicator()),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(_error!, style: TextStyle(color: scheme.error)),
              ),
            if (_note != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(_note!, style: TextStyle(color: scheme.primary)),
              ),
            const SizedBox(height: 12),
            Expanded(
              child: feeds == null
                  ? const Center(child: CircularProgressIndicator())
                  : feeds.isEmpty
                      ? Center(
                          child: Text(
                            'No feeds yet. Paste a site you like above, or import the list from\n'
                            'another feed reader (OPML).',
                            textAlign: TextAlign.center,
                            style: TextStyle(color: scheme.onSurfaceVariant),
                          ),
                        )
                      : ListView.separated(
                          itemCount: feeds.length,
                          separatorBuilder: (_, _) => const Divider(height: 1),
                          itemBuilder: (context, i) {
                            final f = feeds[i];
                            return ListTile(
                              leading: const Icon(Icons.rss_feed),
                              title: Text(f.title, maxLines: 1, overflow: TextOverflow.ellipsis),
                              subtitle: Text(
                                f.lastError != null
                                    ? 'Last check failed: ${f.lastError}'
                                    : '${plural(f.saved, 'article')} saved · checked ${formatWhen(f.lastChecked)}',
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                                style: f.lastError != null ? TextStyle(color: scheme.error) : null,
                              ),
                              onTap: () {
                                Navigator.pop(context);
                                widget.reading.setTag(_tagOf(f.title));
                              },
                              trailing: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  IconButton(
                                    tooltip: 'Check now',
                                    icon: const Icon(Icons.refresh),
                                    onPressed: _busy
                                        ? null
                                        : () => _run(() async {
                                              final n = await core.checkFeeds(id: f.id);
                                              return n == 0 ? 'Nothing new in ${f.title}.' : 'Saving ${plural(n, 'new article')}.';
                                            }),
                                  ),
                                  IconButton(
                                    tooltip: 'Stop following (saved articles stay)',
                                    icon: const Icon(Icons.close),
                                    onPressed: _busy
                                        ? null
                                        : () => _run(() async {
                                              await core.unfollowFeed(id: f.id);
                                              return 'No longer following ${f.title}. Its saved articles stay in the list.';
                                            }),
                                  ),
                                ],
                              ),
                            );
                          },
                        ),
            ),
          ],
        ),
      ),
      actions: [
        TextButton.icon(
          onPressed: _busy
              ? null
              : () => _run(() async {
                    final r = await core.importFeeds();
                    if (r == null) return null;
                    final (n, failed) = r;
                    return 'Following ${plural(n, 'feed')}. New articles will be saved as they appear.'
                        '${failed.isEmpty ? '' : ' Could not read: ${failed.join(', ')}.'}';
                  }),
          icon: const Icon(Icons.upload_file),
          label: const Text('Import (OPML)…'),
        ),
        if (feeds != null && feeds.isNotEmpty) ...[
          TextButton.icon(
            onPressed: _busy
                ? null
                : () => _run(() async {
                      final p = await core.exportFeeds();
                      return p == null ? null : 'Saved the feed list to $p';
                    }),
            icon: const Icon(Icons.download),
            label: const Text('Export…'),
          ),
          TextButton.icon(
            onPressed: _busy
                ? null
                : () => _run(() async {
                      final n = await core.checkFeeds();
                      return n == 0 ? 'No new articles.' : 'Saving ${plural(n, 'new article')}.';
                    }),
            icon: const Icon(Icons.refresh),
            label: const Text('Check all now'),
          ),
        ],
        FilledButton(onPressed: () => Navigator.pop(context), child: const Text('Close')),
      ],
    );
  }

  /// The tag the engine gives a feed's articles (its name, cut at "|", ":" or a dash).
  static String _tagOf(String title) {
    final cut = title.split(RegExp('[|–—:]')).first.trim();
    final t = cut.length > 40 ? cut.substring(0, 40) : cut;
    return t.isEmpty ? 'Feed' : t;
  }
}
