import type {SidebarsConfig} from '@docusaurus/plugin-content-docs';

const sidebars: SidebarsConfig = {
  docs: [
    'index',
    'getting-started',
    {
      type: 'category',
      label: 'Installation',
      items: ['install/server-ubuntu', 'install/server-windows', 'install/server-docker', 'install/client'],
    },
    'usage',
    'storage-backups',
    {type: 'category', label: 'Release notes', items: ['releases/v0.5.1', 'releases/v0.5.0']},
    {
      type: 'category',
      label: 'Project',
      items: ['about/architecture', 'contributing/guidelines'],
    },
    'troubleshooting',
    'uninstall',
  ],
};

export default sidebars;
