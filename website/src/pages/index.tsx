import clsx from 'clsx';
import Link from '@docusaurus/Link';
import useDocusaurusContext from '@docusaurus/useDocusaurusContext';
import Layout from '@theme/Layout';
import Heading from "@theme/Heading";
import styles from "./index.module.css";

function HomepageHeader() {
  const {siteConfig} = useDocusaurusContext();
  return (
    <header className={clsx('hero hero--primary', styles.heroBanner)}>
      <div className="container">
        <Heading as="h1" className="hero__title">{siteConfig.title}</Heading>
        <p className="hero__subtitle">{siteConfig.tagline}</p>
        <div>
          <Link className="button button--secondary button--lg" to="/getting-started">
            Get started — 5 min
          </Link>
        </div>
      </div>
    </header>
  );
}

const features = [
  {title: 'Filesystem-native', desc: 'No SolidWorks plugin. Works through normal files — SolidWorks never knows PDM is there.'},
  {title: 'Content-addressed storage', desc: 'FastCDC chunking + BLAKE3 + zstd. Identical chunks are stored once; big assemblies dedupe for free.'},
  {title: 'Server-authoritative locks', desc: 'Checkout/check-in with leases, heartbeats and auto-expiry. Read-only enforcement on conflict.'},
  {title: 'Self-hosted', desc: 'Single Rust binary + SQLite. Your files never leave your network. S3-compatible storage supported.'},
  {title: 'Desktop, CLI & Web', desc: 'Slint desktop app, pdm-cli, and a React web UI for vaults, users, files, locks and versions.'},
];

export default function Home(): JSX.Element {
  const {siteConfig} = useDocusaurusContext();
  return (
    <Layout title={siteConfig.title} description={siteConfig.tagline}>
      <HomepageHeader />
      <main>
        <section className="container" style={{padding: '4rem 0'}}>
          <div className="row">
            {features.map((f) => (
              <div className="col col--4" key={f.title} style={{marginBottom: '2rem'}}>
                <Heading as="h3">{f.title}</Heading>
                <p>{f.desc}</p>
              </div>
            ))}
          </div>
        </section>
      </main>
    </Layout>
  );
}
