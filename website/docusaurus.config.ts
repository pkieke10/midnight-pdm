import {themes as prismThemes} from 'prism-react-renderer';
import type {Config} from '@docusaurus/types';

const config: Config = {
  title: 'Midnight PDM',
  tagline: 'Self-hosted file locking, versioning & sync for CAD projects',
  favicon: 'img/favicon.ico',
  url: 'https://pkieke10.github.io',
  baseUrl: '/midnight-pdm/',
  onBrokenLinks: 'throw',
  markdown: {
    hooks: {onBrokenMarkdownLinks: 'warn'},
  },
  i18n: {defaultLocale: 'en', locales: ['en']},
  presets: [
    [
      'classic',
      {
        docs: {
          sidebarPath: './sidebars.ts',
          routeBasePath: '/',
        },
        blog: false,
        theme: {customCss: './src/css/custom.css'},
      },
    ],
  ],
  themeConfig: {
    navbar: {
      title: 'Midnight PDM',
      items: [
        {to: '/getting-started', label: 'Docs', position: 'left'},
        {href: 'https://github.com/pkieke10/midnight-pdm', label: 'GitHub', position: 'right'},
      ],
    },
    footer: {
      style: 'dark',
      links: [
        {title: 'Docs', items: [{label: 'Getting Started', to: '/getting-started'}]},
        {title: 'Project', items: [{label: 'GitHub', href: 'https://github.com/pkieke10/midnight-pdm'}]},
      ],
      copyright: `Copyright © ${new Date().getFullYear()} Midnight PDM contributors.`,
    },
    prism: {theme: prismThemes.github, darkTheme: prismThemes.dracula},
  },
} satisfies Config;

export default config;
