import type {SidebarsConfig} from '@docusaurus/plugin-content-docs';

const sidebars: SidebarsConfig = {
  docs: [
    'index',
    'getting-started',
    {
      type: 'category',
      label: 'Installation',
      items: ['install/server-ubuntu', 'install/server-windows', 'install/client'],
    },
    'usage',
    'troubleshooting',
    'uninstall',
  ],
};

export default sidebars;
