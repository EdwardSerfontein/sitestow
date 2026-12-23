import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../app_state.dart';
import '../rust/api/app.dart' as core;
import '../rust/api/types.dart';

/// Quick rules people often want, offered as one-click chips.
const _quickRules = <String, List<String>>{
  'Skip videos': ['-*.mp4', '-*.webm', '-*.mov', '-*.avi', '-*.mkv', '-*.m4v'],
  'Skip archives': ['-*.zip', '-*.rar', '-*.7z', '-*.tar.gz', '-*.iso', '-*.exe', '-*.msi', '-*.dmg'],
  'Skip PDFs': ['-*.pdf'],
  'Skip pages with ?': ['-*?*'],
};

/// Create a copy (project == null) or change an existing one's settings.
Future<void> showCopyForm(BuildContext context, AppState state,
    {ProjectInfo? project, String? initialUrl}) {
  return showDialog(
    context: context,
    builder: (_) =>
        _CopyForm(state: state, project: project, initialUrl: initialUrl),
  );
}

class _CopyForm extends StatefulWidget {
  const _CopyForm({required this.state, this.project, this.initialUrl});

  final AppState state;
  final ProjectInfo? project;
  final String? initialUrl;

  @override
  State<_CopyForm> createState() => _CopyFormState();
}

class _CopyFormState extends State<_CopyForm> {
  late final TextEditingController _urls;
  late final TextEditingController _name;
  late final TextEditingController _rules;
  late CopySettings _s;
  bool _nameEdited = false;
  bool _busy = false;
  String? _error;
  String? _folder;
  ScopePreview? _preview;

  bool get _editing => widget.project != null;

  @override
  void initState() {
    super.initState();
    final p = widget.project;
    _s = p?.settings ??
        core.defaultCopySettings().copyWith(speed: widget.state.settings.defaultSpeed);
    _urls = TextEditingController(text: p?.startUrls.join('\n') ?? widget.initialUrl ?? '');
    _name = TextEditingController(text: p?.name ?? '');
    _nameEdited = p != null;
    _rules = TextEditingController(text: _s.rules.join('\n'));
    _refreshPreview();
  }

  @override
  void dispose() {
    _urls.dispose();
    _name.dispose();
    _rules.dispose();
    super.dispose();
  }

  List<String> get _ruleLines => _rules.text
      .split('\n')
      .map((l) => l.trim())
      .where((l) => l.isNotEmpty)
      .toList();

  void _set(CopySettings s) {
    setState(() => _s = s);
    _refreshPreview();
  }

  void _refreshPreview() {
    if (_urls.text.trim().isEmpty) {
      setState(() => _preview = null);
      return;
    }
    final pv = core.previewCopy(urls: _urls.text, settings: _s.copyWith(rules: _ruleLines));
    setState(() {
      _preview = pv;
      if (!_nameEdited && pv.ok) _name.text = pv.suggestedName;
    });
  }

  Future<void> _submit({bool startNow = true}) async {
    final pv = _preview;
    if (pv == null || !pv.ok) {
      setState(() => _error = pv?.error ?? 'Type the address of a website');
      return;
    }
    setState(() {
      _busy = true;
      _error = null;
    });
    final settings = _s.copyWith(rules: _ruleLines);
    try {
      if (_editing) {
        final p = widget.project!;
        await widget.state.saveProjectSettings(p.id, _name.text, settings);
        // Apply the new settings straight away: copy whatever they now allow. Switching
        // browser mode needs every page fetched again, which is what an update does.
        if (startNow && p.state != ProjectState.notStarted) {
          if (settings.renderScripts != p.settings.renderScripts && p.pages > 0) {
            await widget.state.updateCopy(p.id);
          } else {
            await widget.state.startCopy(p.id);
          }
        }
      } else {
        await widget.state.create(
          name: _name.text,
          urls: _urls.text,
          copySettings: settings,
          folder: _folder,
          startNow: startNow,
        );
      }
      if (mounted) Navigator.pop(context);
    } catch (e) {
      setState(() {
        _busy = false;
        _error = '$e';
      });
    }
  }

  void _addQuick(List<String> rules) {
    final lines = _ruleLines;
    for (final r in rules) {
      if (!lines.contains(r)) lines.add(r);
    }
    _rules.text = lines.join('\n');
    _refreshPreview();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final pv = _preview;

    return Dialog(
      insetPadding: const EdgeInsets.all(24),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 680, maxHeight: 820),
        child: CallbackShortcuts(
          bindings: {
            const SingleActivator(LogicalKeyboardKey.enter, control: true): () => _submit(),
          },
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(24, 22, 24, 8),
                child: Text(_editing ? 'Copy settings' : 'New website copy',
                    style: theme.textTheme.headlineSmall),
              ),
              Flexible(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.fromLTRB(24, 8, 24, 8),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      TextField(
                        controller: _urls,
                        autofocus: !_editing,
                        enabled: !_editing,
                        minLines: 1,
                        maxLines: 4,
                        decoration: InputDecoration(
                          labelText: 'Website address',
                          hintText: 'https://example.com',
                          helperText: _editing
                              ? 'The start address can’t change. Make a new copy for another site.'
                              : 'Several addresses, one per line, are copied together.',
                          prefixIcon: const Icon(Icons.language),
                          border: const OutlineInputBorder(),
                        ),
                        onChanged: (_) => _refreshPreview(),
                      ),
                      const SizedBox(height: 16),
                      TextField(
                        controller: _name,
                        decoration: const InputDecoration(
                          labelText: 'Name',
                          border: OutlineInputBorder(),
                          prefixIcon: Icon(Icons.label_outline),
                        ),
                        onChanged: (_) => _nameEdited = true,
                      ),
                      const SizedBox(height: 20),
                      Text('What to copy', style: theme.textTheme.titleSmall),
                      const SizedBox(height: 8),
                      SegmentedButton<ScopeMode>(
                        segments: const [
                          ButtonSegment(value: ScopeMode.page, label: Text('This page'), icon: Icon(Icons.description_outlined)),
                          ButtonSegment(value: ScopeMode.section, label: Text('This section'), icon: Icon(Icons.folder_outlined)),
                          ButtonSegment(value: ScopeMode.site, label: Text('Whole site'), icon: Icon(Icons.public)),
                          ButtonSegment(value: ScopeMode.subdomains, label: Text('+ subdomains'), icon: Icon(Icons.hub_outlined)),
                        ],
                        selected: {_s.scope},
                        onSelectionChanged: (v) => _set(_s.copyWith(scope: v.first)),
                      ),
                      const SizedBox(height: 12),
                      _PreviewBox(preview: pv),
                      const SizedBox(height: 8),
                      if (_s.scope != ScopeMode.page)
                        SwitchListTile(
                          contentPadding: EdgeInsets.zero,
                          title: const Text('Include files from other websites'),
                          subtitle: const Text(
                              'Images, styles and fonts many sites load from other servers. Without them a copy can look broken.'),
                          value: _s.includeExternalFiles,
                          onChanged: (v) => _set(_s.copyWith(includeExternalFiles: v)),
                        ),
                      SwitchListTile(
                        contentPadding: EdgeInsets.zero,
                        title: Row(children: [
                          const Text('Browser mode'),
                          const SizedBox(width: 8),
                          Container(
                            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
                            decoration: BoxDecoration(
                                color: scheme.tertiaryContainer, borderRadius: BorderRadius.circular(6)),
                            child: Text('For modern sites',
                                style: theme.textTheme.labelSmall?.copyWith(color: scheme.onTertiaryContainer)),
                          ),
                        ]),
                        subtitle: Text(widget.state.browser == null
                            ? 'Needs Microsoft Edge or Google Chrome, which isn’t on this computer.'
                            : 'For sites that build their pages with JavaScript and look empty when copied. '
                                'Each page opens in ${widget.state.browser} first and is saved as you’d see it. Slower.'),
                        value: _s.renderScripts,
                        onChanged: widget.state.browser == null ? null : (v) => _set(_s.copyWith(renderScripts: v)),
                      ),
                      const SizedBox(height: 8),
                      Wrap(
                        spacing: 16,
                        runSpacing: 12,
                        children: [
                          if (_s.scope != ScopeMode.page)
                            _NumberChoice(
                              label: 'How deep',
                              value: _s.maxDepth,
                              options: const {0: 'No limit', 1: '1 click', 2: '2 clicks', 3: '3 clicks', 5: '5 clicks', 10: '10 clicks'},
                              onChanged: (v) => _set(_s.copyWith(maxDepth: v)),
                            ),
                          _NumberChoice(
                            label: 'Most pages',
                            value: _s.maxPages,
                            options: const {0: 'No limit', 50: '50', 200: '200', 1000: '1,000', 5000: '5,000', 20000: '20,000'},
                            onChanged: (v) => _set(_s.copyWith(maxPages: v)),
                          ),
                          _NumberChoice(
                            label: 'Largest copy',
                            value: _s.maxTotalMb,
                            options: const {0: 'No limit', 100: '100 MB', 500: '500 MB', 1024: '1 GB', 5120: '5 GB', 20480: '20 GB'},
                            onChanged: (v) => _set(_s.copyWith(maxTotalMb: v)),
                          ),
                        ],
                      ),
                      const SizedBox(height: 20),
                      Text('Speed', style: theme.textTheme.titleSmall),
                      const SizedBox(height: 8),
                      SegmentedButton<SpeedMode>(
                        segments: const [
                          ButtonSegment(value: SpeedMode.gentle, label: Text('Gentle')),
                          ButtonSegment(value: SpeedMode.normal, label: Text('Normal')),
                          ButtonSegment(value: SpeedMode.fast, label: Text('Fast')),
                        ],
                        selected: {_s.speed},
                        onSelectionChanged: (v) => _set(_s.copyWith(speed: v.first)),
                      ),
                      const SizedBox(height: 6),
                      Text(
                        switch (_s.speed) {
                          SpeedMode.gentle => 'Two connections with a pause between requests. Kindest to small sites.',
                          SpeedMode.normal => 'Four connections with a short pause. Right for most sites.',
                          SpeedMode.fast => 'Eight connections, no pause. For your own sites or big ones. Some sites block copies this fast.',
                        },
                        style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
                      ),
                      const SizedBox(height: 12),
                      Theme(
                        data: theme.copyWith(dividerColor: Colors.transparent),
                        child: ExpansionTile(
                          tilePadding: EdgeInsets.zero,
                          childrenPadding: EdgeInsets.zero,
                          title: const Text('More options'),
                          initiallyExpanded: _ruleLines.isNotEmpty ||
                              !_s.obeyRobots ||
                              _s.browserIdentity ||
                              _s.useSitemap ||
                              _s.autoUpdate != UpdateSchedule.never,
                          children: [
                            Row(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                SizedBox(
                                  width: 210,
                                  child: DropdownButtonFormField<UpdateSchedule>(
                                    initialValue: _s.autoUpdate,
                                    decoration: const InputDecoration(
                                        labelText: 'Keep up to date', border: OutlineInputBorder(), isDense: true),
                                    items: const [
                                      DropdownMenuItem(value: UpdateSchedule.never, child: Text('Only when I ask')),
                                      DropdownMenuItem(value: UpdateSchedule.daily, child: Text('Update every day')),
                                      DropdownMenuItem(value: UpdateSchedule.weekly, child: Text('Update every week')),
                                      DropdownMenuItem(value: UpdateSchedule.monthly, child: Text('Update every month')),
                                    ],
                                    onChanged: (v) {
                                      if (v != null) _set(_s.copyWith(autoUpdate: v));
                                    },
                                  ),
                                ),
                                const SizedBox(width: 16),
                                Expanded(
                                  child: Padding(
                                    padding: const EdgeInsets.only(top: 4),
                                    child: Text(
                                      'Updates fetch only what changed and run while Sitestow is open. '
                                      'Settings can start Sitestow with Windows.',
                                      style: theme.textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
                                    ),
                                  ),
                                ),
                              ],
                            ),
                            SwitchListTile(
                              contentPadding: EdgeInsets.zero,
                              title: const Text('Keep earlier versions'),
                              subtitle: const Text(
                                  'When an update finds a changed page, keep the old one too, so you can open it and see what changed.'),
                              value: _s.keepVersions,
                              onChanged: (v) => _set(_s.copyWith(keepVersions: v)),
                            ),
                            SwitchListTile(
                              contentPadding: EdgeInsets.zero,
                              title: const Text('Follow the site’s robots.txt'),
                              subtitle: const Text('Skip what the site asks programs not to copy. Turn off only for sites you’re allowed to copy in full.'),
                              value: _s.obeyRobots,
                              onChanged: (v) => _set(_s.copyWith(obeyRobots: v)),
                            ),
                            SwitchListTile(
                              contentPadding: EdgeInsets.zero,
                              title: const Text('Use the site’s sitemap'),
                              subtitle: const Text('Also start from every page the site lists in its sitemap, which finds pages no link leads to.'),
                              value: _s.useSitemap,
                              onChanged: (v) => _set(_s.copyWith(useSitemap: v)),
                            ),
                            SwitchListTile(
                              contentPadding: EdgeInsets.zero,
                              title: const Text('Present as a web browser'),
                              subtitle: const Text('Some sites turn away programs they don’t know. This sends a regular browser’s identification instead of Sitestow’s.'),
                              value: _s.browserIdentity,
                              onChanged: (v) => _set(_s.copyWith(browserIdentity: v)),
                            ),
                            const SizedBox(height: 8),
                            Wrap(
                              spacing: 16,
                              runSpacing: 12,
                              children: [
                                _NumberChoice(
                                  label: 'Largest file',
                                  value: _s.maxFileMb,
                                  options: const {0: 'No limit', 10: '10 MB', 50: '50 MB', 200: '200 MB', 1024: '1 GB'},
                                  onChanged: (v) => _set(_s.copyWith(maxFileMb: v)),
                                ),
                                _NumberChoice(
                                  label: 'Time limit',
                                  value: _s.maxMinutes,
                                  options: const {0: 'No limit', 5: '5 minutes', 15: '15 minutes', 60: '1 hour', 240: '4 hours'},
                                  onChanged: (v) => _set(_s.copyWith(maxMinutes: v)),
                                ),
                              ],
                            ),
                            const SizedBox(height: 16),
                            TextField(
                              controller: _rules,
                              minLines: 2,
                              maxLines: 6,
                              style: const TextStyle(fontFamily: 'Consolas'),
                              decoration: const InputDecoration(
                                labelText: 'Your own rules',
                                hintText: '-*/forum/*\n+*.example-cdn.com/*',
                                helperText:
                                    'One per line. “-” skips matching addresses, “+” includes them; * matches anything. The last rule that matches decides.',
                                helperMaxLines: 3,
                                border: OutlineInputBorder(),
                              ),
                              onChanged: (_) => _refreshPreview(),
                            ),
                            const SizedBox(height: 8),
                            Wrap(
                              spacing: 8,
                              runSpacing: 4,
                              children: [
                                for (final e in _quickRules.entries)
                                  ActionChip(
                                    avatar: const Icon(Icons.add, size: 16),
                                    label: Text(e.key),
                                    onPressed: () => _addQuick(e.value),
                                  ),
                              ],
                            ),
                            if (!_editing) ...[
                              const SizedBox(height: 16),
                              ListTile(
                                contentPadding: EdgeInsets.zero,
                                leading: const Icon(Icons.folder_open),
                                title: const Text('Save in'),
                                subtitle: Text(_folder ?? widget.state.settings.baseFolder),
                                trailing: TextButton(
                                  onPressed: () async {
                                    final f = await core.pickFolder(initial: _folder ?? widget.state.settings.baseFolder);
                                    if (f != null) setState(() => _folder = f);
                                  },
                                  child: const Text('Change…'),
                                ),
                              ),
                            ],
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
              if (_error != null)
                Padding(
                  padding: const EdgeInsets.fromLTRB(24, 4, 24, 0),
                  child: Text(_error!, style: TextStyle(color: scheme.error)),
                ),
              Padding(
                padding: const EdgeInsets.fromLTRB(24, 12, 24, 20),
                child: Row(
                  children: [
                    if (!_editing || widget.project!.state != ProjectState.notStarted)
                      TextButton(
                        onPressed: _busy ? null : () => _submit(startNow: false),
                        child: Text(_editing ? 'Save only' : 'Create without starting'),
                      ),
                    const Spacer(),
                    TextButton(
                      onPressed: _busy ? null : () => Navigator.pop(context),
                      child: const Text('Cancel'),
                    ),
                    const SizedBox(width: 8),
                    FilledButton.icon(
                      onPressed: _busy || pv == null || !pv.ok ? null : () => _submit(),
                      icon: Icon(_editing ? Icons.check : Icons.download_for_offline_outlined),
                      label: Text(!_editing
                          ? 'Start copy'
                          : widget.project!.state == ProjectState.notStarted
                              ? 'Save'
                              : 'Save and copy'),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _PreviewBox extends StatelessWidget {
  const _PreviewBox({required this.preview});

  final ScopePreview? preview;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final pv = preview;
    final error = pv != null && !pv.ok;
    final text = pv == null
        ? 'Type an address to see what will be copied.'
        : pv.ok
            ? pv.description
            : pv.error ?? '';
    return AnimatedContainer(
      duration: const Duration(milliseconds: 150),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: error ? scheme.errorContainer : scheme.secondaryContainer.withValues(alpha: 0.6),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(error ? Icons.error_outline : Icons.info_outline,
              size: 20, color: error ? scheme.onErrorContainer : scheme.onSecondaryContainer),
          const SizedBox(width: 10),
          Expanded(
            child: Text(text,
                style: TextStyle(color: error ? scheme.onErrorContainer : scheme.onSecondaryContainer)),
          ),
        ],
      ),
    );
  }
}

class _NumberChoice extends StatelessWidget {
  const _NumberChoice({
    required this.label,
    required this.value,
    required this.options,
    required this.onChanged,
  });

  final String label;
  final int value;
  final Map<int, String> options;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final opts = Map<int, String>.of(options);
    opts.putIfAbsent(value, () => '$value');
    return SizedBox(
      width: 190,
      child: DropdownButtonFormField<int>(
        initialValue: value,
        decoration: InputDecoration(labelText: label, border: const OutlineInputBorder(), isDense: true),
        items: [
          for (final e in opts.entries) DropdownMenuItem(value: e.key, child: Text(e.value)),
        ],
        onChanged: (v) {
          if (v != null) onChanged(v);
        },
      ),
    );
  }
}
