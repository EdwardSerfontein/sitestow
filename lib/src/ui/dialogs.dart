import 'package:material_ui/material_ui.dart';

import '../app_state.dart';
import '../format.dart';
import '../rust/api/app.dart' as core;
import '../rust/api/types.dart';

void _snack(BuildContext context, String text) {
  ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
}

/// Sign in to a copy's site in a browser window, then keep that sign-in for the copy.
Future<void> showSignInDialog(BuildContext context, AppState state, ProjectInfo project) async {
  final browser = state.browser;
  if (browser == null) {
    _snack(context, 'Signing in needs Microsoft Edge or Google Chrome on this computer.');
    return;
  }
  try {
    await core.signInStart(id: project.id);
  } catch (e) {
    if (context.mounted) _snack(context, '$e');
    return;
  }
  if (!context.mounted) return;
  final result = await showDialog<String>(
    context: context,
    barrierDismissible: false,
    builder: (ctx) => _SignInDialog(state: state, project: project, browser: browser),
  );
  if (result != null && context.mounted) _snack(context, result);
}

class _SignInDialog extends StatefulWidget {
  const _SignInDialog({required this.state, required this.project, required this.browser});

  final AppState state;
  final ProjectInfo project;
  final String browser;

  @override
  State<_SignInDialog> createState() => _SignInDialogState();
}

class _SignInDialogState extends State<_SignInDialog> {
  bool _busy = false;
  String? _error;

  Future<void> _done() async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final n = await widget.state.signInFinish(widget.project.id);
      if (mounted) {
        Navigator.pop(context,
            'Signed in. Sitestow keeps the sign-in ($n ${n == 1 ? 'cookie' : 'cookies'}) with this copy and uses it when copying and updating.');
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = '$e';
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final host = Uri.tryParse(widget.project.startUrls.first)?.host ?? 'the site';
    return AlertDialog(
      icon: const Icon(Icons.login),
      title: Text('Sign in to $host'),
      content: SizedBox(
        width: 480,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('A ${widget.browser} window opened at $host.'),
            const SizedBox(height: 12),
            const Text('1. Sign in there as you normally would.'),
            const SizedBox(height: 4),
            const Text('2. Come back here and click Done.'),
            const SizedBox(height: 12),
            Text(
              'Sitestow keeps the sign-in with this copy only, so it can save the pages you see when signed in. '
              'The window uses a fresh, separate browser profile: your own browser and passwords aren’t touched. '
              'You can forget the sign-in at any time from the copy’s menu.',
              style: theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            ),
            if (_error != null) ...[
              const SizedBox(height: 12),
              Text(_error!, style: TextStyle(color: theme.colorScheme.error)),
            ],
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: _busy
              ? null
              : () {
                  core.signInCancel();
                  Navigator.pop(context);
                },
          child: const Text('Cancel'),
        ),
        if (_error != null)
          TextButton(
            onPressed: _busy
                ? null
                : () async {
                    try {
                      await core.signInStart(id: widget.project.id);
                      setState(() => _error = null);
                    } catch (e) {
                      setState(() => _error = '$e');
                    }
                  },
            child: const Text('Open the window again'),
          ),
        FilledButton(onPressed: _busy || _error != null ? null : _done, child: const Text('Done')),
      ],
    );
  }
}

/// What changed in a page's words at the last update.
Future<void> showPageDiff(BuildContext context, ProjectInfo project, String url) async {
  PageDiff diff;
  try {
    diff = await core.pageDiff(id: project.id, url: url);
  } catch (e) {
    if (context.mounted) _snack(context, '$e');
    return;
  }
  if (!context.mounted) return;
  await showDialog(context: context, builder: (ctx) => _DiffDialog(project: project, diff: diff));
}

class _DiffDialog extends StatelessWidget {
  const _DiffDialog({required this.project, required this.diff});

  final ProjectInfo project;
  final PageDiff diff;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final added = Colors.green.shade700;
    final noChange = diff.addedWords == 0 && diff.removedWords == 0;
    return Dialog(
      insetPadding: const EdgeInsets.all(32),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 820, maxHeight: 760),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(24, 22, 24, 4),
              child: Text(diff.title.isEmpty ? 'What changed' : 'What changed: ${diff.title}',
                  style: theme.textTheme.titleLarge, maxLines: 2, overflow: TextOverflow.ellipsis),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(24, 0, 24, 8),
              child: Text(diff.url,
                  maxLines: 1, overflow: TextOverflow.ellipsis, style: theme.textTheme.bodySmall?.copyWith(color: scheme.outline)),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(24, 0, 24, 12),
              child: Wrap(spacing: 16, children: [
                Text('${formatCount(diff.addedWords)} words added', style: TextStyle(color: added)),
                Text('${formatCount(diff.removedWords)} words removed', style: TextStyle(color: scheme.error)),
              ]),
            ),
            const Divider(height: 1),
            Flexible(
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(24, 16, 24, 16),
                child: noChange
                    ? Text(
                        'The words on this page are the same. Something else changed, such as its layout, links or pictures.',
                        style: TextStyle(color: scheme.onSurfaceVariant))
                    : SelectableText.rich(
                        TextSpan(children: [
                          for (final p in diff.pieces)
                            TextSpan(
                              text: p.text,
                              style: switch (p.kind) {
                                1 => TextStyle(
                                    color: added,
                                    backgroundColor: Colors.green.withValues(alpha: 0.15),
                                    fontWeight: FontWeight.w600),
                                2 => TextStyle(
                                    color: scheme.error,
                                    backgroundColor: scheme.error.withValues(alpha: 0.12),
                                    decoration: TextDecoration.lineThrough),
                                _ => TextStyle(color: scheme.onSurfaceVariant),
                              },
                            ),
                        ]),
                        style: theme.textTheme.bodyMedium?.copyWith(height: 1.5),
                      ),
              ),
            ),
            const Divider(height: 1),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 14),
              child: Row(
                children: [
                  TextButton.icon(
                    icon: const Icon(Icons.history),
                    label: const Text('Open the earlier version'),
                    onPressed: () => core.openSavedUrl(id: project.id, url: diff.url, oldVersion: true),
                  ),
                  TextButton.icon(
                    icon: const Icon(Icons.open_in_browser),
                    label: const Text('Open the page now'),
                    onPressed: () => core.openSavedUrl(id: project.id, url: diff.url, oldVersion: false),
                  ),
                  const Spacer(),
                  FilledButton(onPressed: () => Navigator.pop(context), child: const Text('Close')),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}
