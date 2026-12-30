// Only the local development supervisor serves React over HTTP. The desktop
// is the same Rust process used by packaged and offline builds.
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {writeFileSync,unlinkSync} from 'node:fs';
import {randomBytes} from 'node:crypto';
import {fileURLToPath} from 'node:url';
import {createServer} from 'vite';

const [executable,...args]=process.argv.slice(2);
const qa=args.includes('--qa');
const root=fileURLToPath(new URL('../',import.meta.url));
const origin='http://127.0.0.1:5173';
const nonce=randomBytes(18).toString('base64');
const probeName='.native-qa-'+randomBytes(12).toString('hex')+'.css';
const probe=new URL('../ui/'+probeName,import.meta.url);
const server=await createServer({
  configFile:fileURLToPath(new URL('../vite.config.mjs',import.meta.url)),
  experimental:{bundledDev:true},
  html:{cspNonce:nonce},
  server:{host:'127.0.0.1',port:5173,strictPort:true,origin,cors:false,fs:{allow:[root]}},
  plugins:[{
    name:'neuralframe-native-dev',
    configureServer(server) {
      server.middlewares.use('/favicon.ico',(_req,res)=>{res.statusCode=204;res.end();});
    },
    transformIndexHtml:{
      order:'pre',
      handler(html,ctx){
        const desktop=/\/(?:index|overlay-panel)\.html$/.test(ctx.path) || ctx.path==='/';
        const ipc=desktop?' ipc: http://ipc.localhost':'';
        // Match the Electron dev graph. Defer the React entry until the
        // Vite Refresh preamble and bundled CommonJS modules are ready.
        if (qa && (ctx.path==='/' || ctx.path.endsWith('/index.html')))
          html=html.replace('</head>','<link rel="stylesheet" href="/'+probeName+'"></head>');
        return html.replace('<script type="module" src="/src/main.tsx"></script>',
          '<script type="module">import("/src/main.tsx")</script>')
          .replace("script-src 'self'","script-src 'self' 'nonce-"+nonce+"'")
          .replace("img-src 'self' file:","img-src 'self' nf-art: http://nf-art.localhost")
          .replace("connect-src 'none'","connect-src 'self' ws://127.0.0.1:5173"+ipc);
      }
    }
  }]
});
try {
  if (qa) writeFileSync(probe,':root{--nf-dev-qa:before}',{flag:'wx'});
  await server.listen();
  const env={...process.env,NEURALFRAME_DEV_UI:'1'};
  const program=qa?process.execPath:executable;
  const options=qa?['scripts/qa-native.cjs',executable,'--dev-ui',...args.filter(a=>a!=='--qa')]:args;
  const stdio=qa?['ignore','inherit','inherit','ipc']:'inherit';
  const desktop=spawn(program,options,{cwd:root,env,stdio,windowsHide:true});
  if (qa) desktop.on('message',m=>{
    if (m==='refresh-css') writeFileSync(probe,':root{--nf-dev-qa:after}');
  });
  const [code]=await once(desktop,'exit');
  process.exitCode=code??1;
} finally {
  await server.close();
  if (qa) unlinkSync(probe);
}
