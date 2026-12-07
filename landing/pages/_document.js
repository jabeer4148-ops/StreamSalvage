import { Html, Head, Main, NextScript } from 'next/document';

export default function Document() {
  return (
    <Html lang="en">
      <Head />
      <body>
        <Main />
        <NextScript />
        {/* First-party page counter; static pages get it via [[...path]].js. */}
        <script defer src="/t.js" />
      </body>
    </Html>
  );
}
