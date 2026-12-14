filter(n=>sites.includes(+n.dataset.site)).map(n=>{
    const keys=[];let row,use_id;
    for(let e=n;e&&e!==r;e=e.parentElement){
      const identity=e.dataset.k||'',scoped=/^(?:n\d+|m\d+-\d+)(\[.*)$/s.exec(identity);
      if(scoped){
        let frames;try{frames=JSON.parse(scoped[1]);}catch{throw Error('Invalid emitted row frames; rebuild the development publication');}
        const invalid=()=>Error('Invalid emitted row frame; rebuild the development publication');
        if(!Array.isArray(frames))throw invalid();
        for(const frame of frames){
          if(!Array.isArray(frame)||frame.length!==2)throw invalid();
          const [kind,key]=frame;
          if(kind==='u'&&Number.isSafeInteger(key)&&key>=0){
            if(e===n)use_id=key;
          }else if(Number.isSafeInteger(kind)&&kind>=0&&typeof key==='string'&&/:\d+$/.test(key)){
            keys.push(key.slice(0,key.lastIndexOf(':')));
          }else throw invalid();
        }
        break;
      }
      const m=/^n\d+(r\d+:.*):\d+$/.exec(identity);if(m&&m[1]!==row){row=m[1];keys.unshift(row.slice(row.indexOf(':')+1));}
    }
    return {site:+n.dataset.site,use_id,keys,node:null,test_id:n.dataset.testid??null};
  }),
