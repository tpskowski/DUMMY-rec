const http=require('node:http'),fs=require('node:fs'),path=require('node:path');
const allowed=['/assets/EVA-UI-MIT.txt',...['BarlowCondensed','ShareTechMono','Geist'].flatMap(n=>['.ttf','-OFL.txt'].map(ext=>'/assets/fonts/'+n+ext))];
http.createServer((req,res)=>{
 const file=req.url==='/'?path.join(__dirname,'index.html'):allowed.includes(req.url)?path.join(__dirname,'../../..',req.url):null;
 if(!file||!fs.existsSync(file)){res.writeHead(404);return res.end()}
 res.setHeader('Content-Type',file.endsWith('.ttf')?'font/ttf':file.endsWith('.html')?'text/html; charset=utf-8':'text/plain; charset=utf-8');
 fs.createReadStream(file).pipe(res)
}).listen(4393,'127.0.0.1');

