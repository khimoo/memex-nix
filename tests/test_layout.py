"""Run with python3 tests/test_layout.py; set VAULT_TOOLS for integration tests."""
from pathlib import Path
import json
import os
import subprocess
import tempfile
import unittest

ROOT = Path(os.environ.get('LAYOUT_ROOT', Path(__file__).resolve().parents[1]))
SK = ROOT / 'skeleton'
TOOLS = os.environ.get('VAULT_TOOLS')
OLD = ['Registry', 'Goals', 'Tasks', 'FleetingNote', 'Clippings', 'Drafts', 'BufferNotes', 'Reading/math', 'Reading/DB', 'Reading/art', 'Inbox/FleetingNote', 'Inbox/Clippings',
       'Resources/AI', 'Resources/サブスク', 'Resources/メール', 'Resources/住居', 'Resources/学校', 'Resources/絵',
       'Wiki', 'Zettel', 'Reading', 'Writing', 'Knowledge/Reading', 'Knowledge/Writing', 'Action', 'Dailies', 'Reviews', 'Resources', 'Templates', 'Originals', 'Assets', 'references']
NEW = ['Knowledge', 'Knowledge/Wiki', 'Knowledge/Zettel', 'Knowledge/ノート', 'Inbox', 'LifeLogs', 'LifeLogs/Dailies', 'LifeLogs/Reviews', 'LifeLogs/Sessions', 'LifeState', 'LifeState/Action', 'LifeState/Admin', 'attachments', 'Desks', 'System', 'System/Templates', 'System/設計', 'System/計画', 'System/Bases', 'System/参照', '_scratch']


def run(*args, check=True):
    return subprocess.run(args, text=True, capture_output=True, check=check)


class Layout(unittest.TestCase):
    def test_new_layout_replaces_old(self):
        for name in NEW:
            self.assertTrue((SK/name).is_dir(), name)
        for name in OLD:
            self.assertFalse((SK/name).exists(), name)
        for name in ['行動', '未処理', '再調査', '実務']:
            self.assertTrue((SK/f'System/Bases/{name}.base').is_file())

    def test_shared_instructions_and_private_exclusions(self):
        self.assertEqual((SK/'CLAUDE.md').read_text().strip(), '@AGENTS.md')
        self.assertTrue((SK/'.claude/skills').is_symlink())
        self.assertEqual((SK/'.claude/skills').resolve(), (SK/'.agents/skills').resolve())
        for name in ['IndexNote.md', '.claude/settings.json', '.codex/config.toml', '.agents/skills/proofreading-drafts', '.agents/skills/reading-math-closely/references/引用基準-InverseLimits-1.9.md']:
            self.assertFalse((SK/name).exists(), name)
        self.assertNotIn('移行中', (SK/'AGENTS.md').read_text())
        self.assertNotIn('## F01', (SK/'System/失敗記録.md').read_text())
        home = (SK/'Home.md').read_text()
        for text in ['旧記録', 'ingram-inverse-limits', '人体デッサン', '移行の確認待ち']:
            self.assertNotIn(text, home)

    def assert_current_guide(self, text):
        for phrase in ['従来の階層構造を維持', '元の同期コピーは当面',
                       '旧環境から移行した', '移行前のチェック記号', '今回退避された',
                       'Knowledge/Reading', 'Knowledge/Writing', '~/Reading/Library']:
            self.assertNotIn(phrase, text)
        self.assertIn('`Knowledge/ノート/`', text)
        self.assertIn('知識候補と、保存して参照するWebクリップを分けて置く。', text)
        self.assertIn('既存タスクの作成日や開始日などのメタデータはそのまま維持する。', text)
        self.assertIn('その PC だけに置くものは `.gitignore` に書く。', text)

    def test_shared_guide_starts_from_current_layout(self):
        self.assert_current_guide((SK/'README.md').read_text())

    def test_settings_match_dashboard_and_templates(self):
        tasks = json.loads((SK/'.obsidian/plugins/obsidian-tasks-plugin/data.json').read_text())
        self.assertEqual(tasks['globalQuery'], r'path regex matches /^(LifeState\/(Action|Admin)|LifeLogs\/(Dailies|Reviews))\//')
        self.assertFalse(tasks['useFilenameAsScheduledDate'])
        self.assertEqual(tasks['filenameAsDateFolders'], [])
        statuses = tasks['statusSettings']['coreStatuses'] + tasks['statusSettings']['customStatuses']
        self.assertEqual({s['symbol'] for s in statuses}, {' ', '/', 'w', 's', 'x', '-'})
        journals = json.loads((SK/'.obsidian/plugins/journals/data.json').read_text())['journals']
        for name in ['daily', 'weekly', 'monthly']:
            self.assertFalse(journals[name]['autoCreate'])
            for template in journals[name]['templates']:
                self.assertTrue((SK/template).is_file(), template)
        git = json.loads((SK/'.obsidian/plugins/obsidian-git/data.json').read_text())
        self.assertFalse(git['autoPullOnBoot'])

    def test_frontmatter_templates_have_only_needed_defaults(self):
        for name in ['TemplateWeeklyReview.md', 'TemplateMonthly.md']:
            text = (SK/'System/Templates'/name).read_text()
            self.assertTrue(text.startswith('---\ncompleted: false\n---\n'))
            self.assertNotIn('reviewed:', text)
            self.assertNotIn('period:', text)
        for name in ['TemplateDailyJournal.md', 'TemplateResource.md']:
            self.assertFalse((SK/'System/Templates'/name).read_text().startswith('---'))
        self.assertFalse((SK/'System/Templates/TemplateAction.md').exists())

    def test_daily_template_dependencies_are_distributed(self):
        daily = (SK/'System/Templates/TemplateDailyJournal.md').read_text()
        self.assertIn('セッション.base', daily)
        self.assertTrue((SK/'System/Bases/セッション.base').is_file())
        self.assertTrue((SK/'System/Views/daily-edits/view.js').is_file())

    def test_property_types_and_active_queries_match_redesign(self):
        types = json.loads((SK/'.obsidian/types.json').read_text())['types']
        self.assertEqual(types['review'], 'checkbox')
        self.assertEqual(types['completed'], 'checkbox')
        self.assertEqual(types['status'], 'text')
        for name in ['ai_generated', 'focus', 'kind', 'goal', 'reviewed', 'confirmed', 'evidence']:
            self.assertNotIn(name, types)
        review = (SK/'System/Bases/再調査.base').read_text()
        self.assertIn('note.review == true', review)
        self.assertNotIn('ai_generated', review)
        self.assertIn('Inbox/知識候補', (SK/'System/Bases/未処理.base').read_text())
        self.assertIn('p.completed !== true', (SK/'Home.md').read_text())
        self.assertTrue((SK/'System/参照/プロパティ.md').is_file())

    def test_creation_defaults_do_not_execute_in_import_folders(self):
        config = json.loads((SK/'.obsidian/plugins/templater-obsidian/data.json').read_text())
        self.assertEqual(config['trigger_on_file_creation_mode'], 'folder')
        self.assertEqual(config['folder_templates'], [])
        ignored = {item['folder'] for item in config['ignore_folders_on_creation']}
        self.assertTrue({'Inbox', 'Knowledge', 'LifeLogs', 'LifeState/Admin', 'attachments', 'System', '.scratch'} <= ignored)
        self.assertFalse(config['startup_templates'])
        self.assertFalse(config['user_scripts_folder'])
        self.assertIn('templater-obsidian', json.loads((SK/'.obsidian/community-plugins.json').read_text()))
        self.assertEqual(json.loads((SK/'.obsidian/plugins/journals/data.json').read_text())['journals']['weekly']['dateFormat'], 'GGGG-[W]WW')

    @unittest.skipUnless(TOOLS, 'set VAULT_TOOLS to run built tools')
    def test_fresh_seed_preserves_links_and_existing_files(self):
        with tempfile.TemporaryDirectory(prefix='vault-layout-') as temp:
            vault = Path(temp)/'vault'
            run(f'{TOOLS}/init-vault', str(vault))
            run(f'{TOOLS}/seed-vault', '--obsidian', str(vault))
            self.assertIn('not((mimeencoding=us-ascii)or(mimeencoding=utf-8))', (vault/'.gitattributes').read_text())
            self.assertFalse((vault/'Assets/Originals').exists())
            self.assertFalse((vault/'Assets/references').exists())
            self.assertTrue((vault/'.claude/skills').is_symlink())
            self.assertTrue((vault/'.claude/skills/lint-zettel/SKILL.md').is_file())
            for name in json.loads((vault/'.obsidian/community-plugins.json').read_text()):
                self.assertTrue((vault/'.obsidian/plugins'/name/'manifest.json').is_file(), name)
            for name in NEW:
                self.assertTrue((vault/name).is_dir(), name)
            for name in OLD:
                self.assertFalse((vault/name).exists(), name)
            self.assertNotEqual(run('git', '-C', str(vault), 'check-ignore', 'attachments/source.pdf', check=False).returncode, 0)
            for name in ['_scratch/output.txt']:
                self.assertEqual(run('git', '-C', str(vault), 'check-ignore', name).returncode, 0)
            (vault/'Home.md').write_text('user content\n')
            (vault/'.obsidian/app.json').write_text('{"user": true}\n')
            run(f'{TOOLS}/seed-vault', '--obsidian', str(vault))
            self.assertEqual((vault/'Home.md').read_text(), 'user content\n')
            self.assertEqual((vault/'.obsidian/app.json').read_text(), '{"user": true}\n')

    @unittest.skipUnless(TOOLS, 'set VAULT_TOOLS to run built tools')
    def test_live_skeleton_keeps_existing_vault_content(self):
        with tempfile.TemporaryDirectory(prefix='vault-links-') as temp:
            vault = Path(temp) / 'vault'
            vault.mkdir()
            (vault / 'Home.md').write_text('existing note')
            command = (f'{TOOLS}/seed-vault', '--links-only', '--link-source', str(SK), str(vault))
            run(*command)
            run(*command)
            self.assertEqual((vault / 'Home.md').read_text(), 'existing note')
            self.assertEqual(os.readlink(vault / 'AGENTS.md'), str(SK / 'AGENTS.md'))
            self.assertFalse((vault / '.obsidian').exists())
            self.assertFalse((vault / '.gitattributes').exists())


if __name__ == '__main__':
    unittest.main()
