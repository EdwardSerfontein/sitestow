import 'package:material_ui/material_ui.dart';

import '../app_state.dart';
import '../rust/api/app.dart' as core;
import '../rust/api/types.dart';

Future<void> showSettingsDialog(BuildContext context, AppState state) =>
    showDialog(context: context, builder: (_) => _SettingsDialog(state: state));

class _SettingsDialog extends StatefulWidget {
  const _SettingsDialog({required this.state});

  final AppState state;

  @override
  State<_SettingsDialog> createState() => _SettingsDialogState();
}

class _SettingsDialogState extends State<_SettingsDialog> {
  late AppSettings _s = widget.state.settings;

  String? _error;

  void _set({String? baseFolder, bool? notify, SpeedMode? speed, bool? startWithWindows}) {
    setState(() {
      _s = AppSettings(
        baseFolder: baseFolder ?? _s.baseFolder,
        notifyOnFinish: notify ?? _s.notifyOnFinish,
        defaultSpeed: speed ?? _s.defaultSpeed,
        startWithWindows: startWithWindows ?? _s.startWithWindows,
      );
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return AlertDialog(
      title: const Text('Settings'),
      content: SizedBox(
        width: 520,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            ListTile(
              contentPadding: EdgeInsets.zero,
              leading: const Icon(Icons.folder_open),
              title: const Text('Save new copies in'),
              subtitle: Text(_s.baseFolder),
              trailing: TextButton(
                onPressed: () async {
                  final f = await core.pickFolder(initial: _s.baseFolder);
                  if (f != null) _set(baseFolder: f);
                },
                child: const Text('Change…'),
              ),
            ),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              secondary: const Icon(Icons.notifications_outlined),
              title: const Text('Notify me when a copy finishes'),
              value: _s.notifyOnFinish,
              onChanged: (v) => _set(notify: v),
            ),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              secondary: const Icon(Icons.schedule),
              title: const Text('Start Sitestow with Windows'),
              subtitle: const Text('Opens minimized when you sign in to Windows, so scheduled updates run.'),
              value: _s.startWithWindows,
              onChanged: (v) => _set(startWithWindows: v),
            ),
            const SizedBox(height: 8),
            Text('Speed for new copies', style: theme.textTheme.titleSmall),
            const SizedBox(height: 8),
            SegmentedButton<SpeedMode>(
              segments: const [
                ButtonSegment(value: SpeedMode.gentle, label: Text('Gentle')),
                ButtonSegment(value: SpeedMode.normal, label: Text('Normal')),
                ButtonSegment(value: SpeedMode.fast, label: Text('Fast')),
              ],
              selected: {_s.defaultSpeed},
              onSelectionChanged: (v) => _set(speed: v.first),
            ),
            const SizedBox(height: 20),
            const Divider(),
            const SizedBox(height: 8),
            if (_error != null) ...[
              Text(_error!, style: TextStyle(color: theme.colorScheme.error)),
              const SizedBox(height: 8),
            ],
            Text('Sitestow 1.1 · free software under the GPL-3.0', style: theme.textTheme.bodySmall),
            const SizedBox(height: 4),
            InkWell(
              onTap: () => core.openUrl(url: 'https://github.com/EdwardSerfontein/sitestow'),
              child: Text('github.com/EdwardSerfontein/sitestow',
                  style: theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.primary)),
            ),
          ],
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
        FilledButton(
          onPressed: () async {
            try {
              await widget.state.saveSettings(_s);
              if (context.mounted) Navigator.pop(context);
            } catch (e) {
              setState(() => _error = '$e');
            }
          },
          child: const Text('Save'),
        ),
      ],
    );
  }
}
