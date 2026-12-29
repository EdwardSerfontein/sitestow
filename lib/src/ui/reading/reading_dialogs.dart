import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../reading_state.dart';
import '../../rust/api/app.dart' as core;
import '../../rust/api/types.dart';
import 'reader_view.dart' show highlightColors;

/// Ask for a note for a new highlight. Null if cancelled.
Future<String?> showNoteDialog(BuildContext context, {required String quote}) {
  final note = TextEditingController();
  return showDialog<String>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('Add a note'),
      content: SizedBox(
        width: 460,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text('“$quote”', maxLines: 4, overflow: TextOverflow.ellipsis, style: const TextStyle(fontStyle: FontStyle.italic)),
            const SizedBox(height: 14),
            TextField(
              controller: note,
              autofocus: true,
              minLines: 3,
              maxLines: 8,
              decoration: const InputDecoration(hintText: 'Your note', border: OutlineInputBorder()),
            ),
          ],
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
        FilledButton(onPressed: () => Navigator.pop(context, note.text), child: const Text('Highlight')),
      ],
    ),
  );
}

class HighlightEdit {
  const HighlightEdit({required this.note, required this.color, this.delete = false});
  final String note;
  final int color;
  final bool delete;
}

/// Change a highlight's note or colour, or remove it.
Future<HighlightEdit?> showHighlightDialog(BuildContext context, Highlight h) {
  final note = TextEditingController(text: h.note);
  var color = h.color;
  return showDialog<HighlightEdit>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, setState) => AlertDialog(
        title: const Text('Highlight'),
        content: SizedBox(
          width: 460,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Container(
                padding: const EdgeInsets.only(left: 12),
                decoration: BoxDecoration(border: Border(left: BorderSide(color: highlightColors[color.clamp(0, 3)], width: 4))),
                child: Text(h.text, maxLines: 6, overflow: TextOverflow.ellipsis),
              ),
              const SizedBox(height: 14),
              Row(
                children: [
                  const Text('Colour'),
                  const SizedBox(width: 12),
                  for (var i = 0; i < highlightColors.length; i++)
                    Padding(
                      padding: const EdgeInsets.only(right: 8),
                      child: InkWell(
                        customBorder: const CircleBorder(),
                        onTap: () => setState(() => color = i),
                        child: Container(
                          width: 28,
                          height: 28,
                          decoration: BoxDecoration(
                            color: highlightColors[i],
                            shape: BoxShape.circle,
                            border: Border.all(
                              color: i == color ? Theme.of(context).colorScheme.onSurface : Colors.transparent,
                              width: 2,
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
              const SizedBox(height: 14),
              TextField(
                controller: note,
                autofocus: true,
                minLines: 3,
                maxLines: 8,
                decoration: const InputDecoration(hintText: 'Note', border: OutlineInputBorder()),
              ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, HighlightEdit(note: note.text, color: color, delete: true)),
            child: Text('Remove highlight', style: TextStyle(color: Theme.of(context).colorScheme.error)),
          ),
          TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
          FilledButton(
            onPressed: () => Navigator.pop(context, HighlightEdit(note: note.text, color: color)),
            child: const Text('Save'),
          ),
        ],
      ),
    ),
  );
}

/// Edit an article's tags. Null if cancelled.
Future<List<String>?> showTagsDialog(BuildContext context, List<String> current, List<String> known) {
  final tags = [...current];
  final input = TextEditingController();
  return showDialog<List<String>>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, setState) {
        void add(String raw) {
          for (final part in raw.split(',')) {
            final t = part.trim().replaceFirst(RegExp(r'^#'), '');
            if (t.isNotEmpty && !tags.any((x) => x.toLowerCase() == t.toLowerCase())) tags.add(t);
          }
          input.clear();
          setState(() {});
        }

        final suggestions = known.where((k) => !tags.any((t) => t.toLowerCase() == k.toLowerCase())).toList();
        return AlertDialog(
          title: const Text('Tags'),
          content: SizedBox(
            width: 460,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (tags.isEmpty) const Text('No tags yet.'),
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [
                    for (final t in tags) InputChip(label: Text(t), onDeleted: () => setState(() => tags.remove(t))),
                  ],
                ),
                const SizedBox(height: 12),
                TextField(
                  controller: input,
                  autofocus: true,
                  decoration: InputDecoration(
                    hintText: 'Add a tag (press Enter)',
                    border: const OutlineInputBorder(),
                    suffixIcon: IconButton(icon: const Icon(Icons.add), onPressed: () => add(input.text)),
                  ),
                  onSubmitted: add,
                ),
                if (suggestions.isNotEmpty) ...[
                  const SizedBox(height: 12),
                  Text('Your tags', style: Theme.of(context).textTheme.labelMedium),
                  const SizedBox(height: 6),
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [for (final s in suggestions.take(30)) ActionChip(label: Text(s), onPressed: () => add(s))],
                  ),
                ],
              ],
            ),
          ),
          actions: [
            TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
            FilledButton(
              onPressed: () {
                if (input.text.trim().isNotEmpty) add(input.text);
                Navigator.pop(context, tags);
              },
              child: const Text('Save'),
            ),
          ],
        );
      },
    ),
  );
}

Future<bool> confirmDeleteArticle(BuildContext context, Article a) async {
  final ok = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('Delete this article?'),
      content: Text(
        '“${a.title}” and its saved files will be deleted${a.highlights > 0 ? ', with its ${a.highlights} highlights' : ''}. '
        'To keep it but take it off the Unread list, archive it instead.',
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context, false), child: const Text('Cancel')),
        FilledButton(onPressed: () => Navigator.pop(context, true), child: const Text('Delete')),
      ],
    ),
  );
  return ok ?? false;
}

/// Text size, font, width and colours of the reader.
Future<void> showReaderPrefs(BuildContext context, ReadingState reading) {
  return showDialog<void>(
    context: context,
    builder: (context) => ListenableBuilder(
      listenable: reading,
      builder: (context, _) {
        final p = reading.prefs;
        return AlertDialog(
          title: const Text('Text and colours'),
          content: SizedBox(
            width: 420,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                SegmentedButton<bool>(
                  segments: const [
                    ButtonSegment(value: true, label: Text('Serif', style: TextStyle(fontFamily: 'Georgia'))),
                    ButtonSegment(value: false, label: Text('Sans serif', style: TextStyle(fontFamily: 'Segoe UI'))),
                  ],
                  selected: {p.serif},
                  onSelectionChanged: (s) => reading.savePrefs(p.copyWith(serif: s.first)),
                ),
                const SizedBox(height: 16),
                Text('Size: ${p.fontSize.round()}'),
                Slider(
                  value: p.fontSize.clamp(13, 32),
                  min: 13,
                  max: 32,
                  divisions: 19,
                  onChanged: (v) => reading.savePrefs(p.copyWith(fontSize: v)),
                ),
                Text('Line spacing: ${p.lineHeight.toStringAsFixed(1)}'),
                Slider(
                  value: p.lineHeight.clamp(1.2, 2.2),
                  min: 1.2,
                  max: 2.2,
                  divisions: 10,
                  onChanged: (v) => reading.savePrefs(p.copyWith(lineHeight: v)),
                ),
                Text('Width: ${p.width.round()}'),
                Slider(
                  value: p.width.clamp(480, 1200),
                  min: 480,
                  max: 1200,
                  divisions: 18,
                  onChanged: (v) => reading.savePrefs(p.copyWith(width: v)),
                ),
                const SizedBox(height: 8),
                SegmentedButton<int>(
                  segments: const [
                    ButtonSegment(value: 0, label: Text('Auto')),
                    ButtonSegment(value: 1, label: Text('Light')),
                    ButtonSegment(value: 2, label: Text('Sepia')),
                    ButtonSegment(value: 3, label: Text('Dark')),
                  ],
                  selected: {p.theme},
                  onSelectionChanged: (s) => reading.savePrefs(p.copyWith(theme: s.first)),
                ),
                const SizedBox(height: 16),
                Text('Reading aloud: ${p.speechRate == 0 ? 'normal speed' : p.speechRate > 0 ? 'faster (+${p.speechRate})' : 'slower (${p.speechRate})'}'),
                Slider(
                  value: p.speechRate.toDouble().clamp(-5, 5),
                  min: -5,
                  max: 5,
                  divisions: 10,
                  onChanged: (v) => reading.savePrefs(p.copyWith(speechRate: v.round())),
                ),
              ],
            ),
          ),
          actions: [FilledButton(onPressed: () => Navigator.pop(context), child: const Text('Done'))],
        );
      },
    ),
  );
}

/// Save an article by its address.
Future<void> showSaveArticleDialog(BuildContext context, ReadingState reading, {String? initialUrl}) {
  final url = TextEditingController(text: initialUrl ?? '');
  final tags = <String>[];
  final tagInput = TextEditingController();
  String? error;
  var busy = false;
  return showDialog<void>(
    context: context,
    builder: (dialogContext) => StatefulBuilder(
      builder: (context, setState) {
        void addTag(String raw) {
          for (final part in raw.split(',')) {
            final t = part.trim().replaceFirst(RegExp(r'^#'), '');
            if (t.isNotEmpty && !tags.any((x) => x.toLowerCase() == t.toLowerCase())) tags.add(t);
          }
          tagInput.clear();
          setState(() {});
        }

        Future<void> save() async {
          if (tagInput.text.trim().isNotEmpty) addTag(tagInput.text);
          setState(() {
            busy = true;
            error = null;
          });
          try {
            final r = await reading.save(url.text.trim(), tags);
            if (!context.mounted) return;
            Navigator.pop(context);
            ScaffoldMessenger.of(context).showSnackBar(SnackBar(
              content: Text(r.isNew ? 'Saving the article…' : 'That article is already in your reading list'),
              persist: false,
              action: SnackBarAction(label: 'Open', onPressed: () => reading.open(r.article.id)),
            ));
          } catch (e) {
            setState(() {
              busy = false;
              error = '$e';
            });
          }
        }

        final suggestions = reading.allTags.where((k) => !tags.any((t) => t.toLowerCase() == k.toLowerCase())).take(12).toList();
        return AlertDialog(
          title: const Text('Save an article'),
          content: SizedBox(
            width: 520,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                TextField(
                  controller: url,
                  autofocus: true,
                  decoration: InputDecoration(
                    labelText: 'Article address',
                    hintText: 'https://…',
                    prefixIcon: const Icon(Icons.link),
                    border: const OutlineInputBorder(),
                    errorText: error,
                    suffixIcon: IconButton(
                      tooltip: 'Paste',
                      icon: const Icon(Icons.content_paste),
                      onPressed: () async {
                        final t = (await Clipboard.getData(Clipboard.kTextPlain))?.text?.trim();
                        if (t != null) url.text = t;
                      },
                    ),
                  ),
                  onSubmitted: (_) => save(),
                ),
                const SizedBox(height: 14),
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [for (final t in tags) InputChip(label: Text(t), onDeleted: () => setState(() => tags.remove(t)))],
                ),
                if (tags.isNotEmpty) const SizedBox(height: 8),
                TextField(
                  controller: tagInput,
                  decoration: const InputDecoration(
                    labelText: 'Tags (optional)',
                    hintText: 'Type a tag and press Enter',
                    prefixIcon: Icon(Icons.sell_outlined),
                    border: OutlineInputBorder(),
                    isDense: true,
                  ),
                  onSubmitted: addTag,
                ),
                if (suggestions.isNotEmpty) ...[
                  const SizedBox(height: 8),
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [for (final s in suggestions) ActionChip(label: Text(s), onPressed: () => addTag(s))],
                  ),
                ],
                const SizedBox(height: 12),
                Text(
                  'Sitestow saves the article’s text and pictures so you can read it offline, without ads. '
                  'Saving from the web browser is quicker: see Save from your browser in the reading list’s menu.',
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
          ),
          actions: [
            TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
            FilledButton(onPressed: busy ? null : save, child: const Text('Save')),
          ],
        );
      },
    ),
  );
}

/// Set up the bookmark that saves the page you're on in the browser.
Future<void> showBrowserSavingDialog(BuildContext context) async {
  BrowserSaving info;
  try {
    info = await core.browserSaving();
  } catch (e) {
    if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
    return;
  }
  if (!context.mounted) return;
  await showDialog<void>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('Save from your browser'),
      content: SizedBox(
        width: 520,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'Add a “Save to Sitestow” button to your browser’s bookmarks bar. '
              'Then one click saves the article you’re reading, while Sitestow is open.',
            ),
            const SizedBox(height: 14),
            const Text('1. Click Open the setup page.\n'
                '2. Drag the green button on that page to your bookmarks bar (Ctrl+Shift+B shows the bar).'),
            const SizedBox(height: 10),
            const Text('Or copy the bookmark and paste it as the address of a new bookmark.'),
            if (!info.stable) ...[
              const SizedBox(height: 12),
              Text(
                'Another program is using Sitestow’s usual connection, so this bookmark only works until Sitestow closes.',
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ],
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () async {
            await Clipboard.setData(ClipboardData(text: info.bookmarklet));
            if (context.mounted) {
              ScaffoldMessenger.of(context).showSnackBar(const SnackBar(content: Text('Bookmark copied')));
            }
          },
          child: const Text('Copy the bookmark'),
        ),
        FilledButton(
          onPressed: () {
            core.openUrl(url: info.setupPage);
            Navigator.pop(context);
          },
          child: const Text('Open the setup page'),
        ),
      ],
    ),
  );
}

/// Sign in to a site in a browser window, so articles behind a sign-in can be saved.
Future<void> showReadingSignInDialog(BuildContext context) async {
  final url = TextEditingController();
  var sites = <String>[];
  try {
    sites = await core.readingSignedInSites();
  } catch (_) {}
  if (!context.mounted) return;
  var open = false;
  var busy = false;
  String? error;
  String? done;
  await showDialog<void>(
    context: context,
    barrierDismissible: false,
    builder: (context) => StatefulBuilder(
      builder: (context, setState) {
        Future<void> start() async {
          setState(() {
            busy = true;
            error = null;
            done = null;
          });
          try {
            await core.readingSignInStart(url: url.text.trim());
            setState(() => open = true);
          } catch (e) {
            setState(() => error = '$e');
          }
          setState(() => busy = false);
        }

        Future<void> finish() async {
          setState(() => busy = true);
          try {
            final n = await core.readingSignInFinish();
            sites = await core.readingSignedInSites();
            setState(() {
              open = false;
              done = 'Signed in ($n cookies kept). Articles from that site are now saved as you see them when signed in.';
            });
          } catch (e) {
            setState(() {
              open = false;
              error = '$e';
            });
          }
          setState(() => busy = false);
        }

        return AlertDialog(
          title: const Text('Sign in to a site'),
          content: SizedBox(
            width: 520,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                const Text(
                  'For sites you subscribe to. A browser window opens at the site: sign in there, then click Done here. '
                  'Sitestow keeps the sign-in for that site only, on this computer. It never sees your password.',
                ),
                const SizedBox(height: 14),
                TextField(
                  controller: url,
                  enabled: !open,
                  decoration: InputDecoration(
                    labelText: 'Site',
                    hintText: 'e.g. nytimes.com',
                    border: const OutlineInputBorder(),
                    errorText: error,
                  ),
                  onSubmitted: (_) => start(),
                ),
                if (done != null) ...[
                  const SizedBox(height: 10),
                  Text(done!, style: TextStyle(color: Theme.of(context).colorScheme.primary)),
                ],
                if (sites.isNotEmpty) ...[
                  const SizedBox(height: 16),
                  Text('Signed in to', style: Theme.of(context).textTheme.labelLarge),
                  for (final s in sites)
                    ListTile(
                      dense: true,
                      contentPadding: EdgeInsets.zero,
                      leading: const Icon(Icons.lock_outline, size: 18),
                      title: Text(s),
                      trailing: TextButton(
                        onPressed: () async {
                          await core.readingForgetSignIn(site: s);
                          sites = await core.readingSignedInSites();
                          setState(() {});
                        },
                        child: const Text('Forget'),
                      ),
                    ),
                ],
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: busy
                  ? null
                  : () async {
                      if (open) await core.readingSignInCancel();
                      if (context.mounted) Navigator.pop(context);
                    },
              child: Text(open ? 'Cancel' : 'Close'),
            ),
            if (open)
              FilledButton(onPressed: busy ? null : finish, child: const Text('Done, keep the sign-in'))
            else
              FilledButton(onPressed: busy ? null : start, child: const Text('Open the sign-in window')),
          ],
        );
      },
    ),
  );
}
