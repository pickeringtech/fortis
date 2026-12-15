//! Raw package metadata for models. Imported shapes retain their defining lexical environment.
use std::collections::{BTreeMap,BTreeSet};
use std::path::{Path,PathBuf};
use super::{Model,Scalar,TypeDef};
use fortis_diag::paths::shown;
use fortis_syntax::view::{declarations,imports,N};

#[derive(Clone,Debug)]
pub struct SourcePackage {pub dir:PathBuf,pub name:String,pub version:String,pub root:Option<String>,pub exports:BTreeSet<String>,pub dependencies:BTreeMap<String,String>,pub modules:BTreeMap<String,PathBuf>}
type Package=SourcePackage;
thread_local! {static ACTIVE:std::cell::RefCell<Vec<SourcePackage>>=const {std::cell::RefCell::new(Vec::new())};}
/// The resolver supplies its actual graph, including custom search paths and simultaneously loaded versions.
pub fn with_packages<T>(packages:Vec<SourcePackage>,f:impl FnOnce()->T)->T{
    struct Restore(Vec<SourcePackage>);
    impl Drop for Restore{fn drop(&mut self){ACTIVE.with(|a|*a.borrow_mut()=std::mem::take(&mut self.0));}}
    let _restore=Restore(ACTIVE.with(|a|std::mem::replace(&mut *a.borrow_mut(),packages)));f()
}
fn canonical(path:&Path)->PathBuf{fortis_diag::paths::canonical(path).unwrap_or_else(|_|if path.is_absolute(){path.to_path_buf()}else{std::env::current_dir().unwrap_or_default().join(path)})}
fn unquote(s:&str)->String{s.trim().trim_matches(['\'','"']).to_string()}
fn manifest(dir:&Path)->Option<Package>{
    let text=std::fs::read_to_string(dir.join("project.yaml")).ok()?;
    let mut values=BTreeMap::new();let mut dependencies=BTreeMap::new();let mut section="";
    for line in text.lines(){
        let line=line.split('#').next().unwrap_or("");
        if line.trim().is_empty(){continue;}
        let(k,v)=line.trim().split_once(':')?;
        if line.starts_with(' ') {if section=="dependencies"{dependencies.insert(k.trim().into(),unquote(v));}}
        else{section=k.trim();values.insert(k.trim().to_string(),unquote(v));}
    }
    let mut files=vec![];super::super::ft_files(&dir.join("src"),&mut files);
    let modules=files.into_iter().filter_map(|p|Some((shown(p.strip_prefix(dir.join("src")).ok()?.with_extension("")).replace('/',"."),canonical(&p)))).collect();
    let exports=values.get("exports").map(|s|s.trim_start_matches('[').trim_end_matches(']').split(',').map(unquote).filter(|s|!s.is_empty()).collect()).unwrap_or_default();
    Some(Package{dir:canonical(dir),name:values.get("name")?.clone(),version:values.get("version")?.clone(),root:values.get("root").cloned(),exports,dependencies,modules})
}
fn repo()->PathBuf{canonical(&super::super::toolchain_root())}
/// The package's sources as one elaboration reads them. A file's text, tree, declarations and bindings depend only on
/// the texts and the package graph, which `new` fixes, so each is computed once per instance (D-2241: every lookup
/// parsed the module again, several times per imported name).
struct Sources {file:PathBuf,texts:BTreeMap<PathBuf,String>,packages:BTreeMap<PathBuf,Package>,owners:BTreeMap<PathBuf,PathBuf>,shapes:BTreeMap<(PathBuf,String),Scalar>,found:BTreeMap<PathBuf,BTreeMap<String,Model>>,package:Option<PathBuf>,
    trees:BTreeMap<PathBuf,Option<std::rc::Rc<fortis_syntax::Parsed>>>,declared:BTreeMap<PathBuf,BTreeMap<String,bool>>,bound:BTreeMap<PathBuf,BTreeMap<String,(PathBuf,String)>>}
impl Sources {
    fn new(text:&str,file:&Path)->Self{
        let file=canonical(file);let mut s=Self{file:file.clone(),texts:BTreeMap::from([(file.clone(),text.into())]),packages:BTreeMap::new(),owners:BTreeMap::new(),shapes:BTreeMap::new(),found:BTreeMap::new(),package:None,trees:BTreeMap::new(),declared:BTreeMap::new(),bound:BTreeMap::new()};
        for mut package in ACTIVE.with(|a|a.borrow().clone()){
            package.dir=canonical(&package.dir);
            for path in package.modules.values_mut(){*path=canonical(path);s.owners.insert(path.clone(),package.dir.clone());}
            s.packages.insert(package.dir.clone(),package);
        }
        for parent in file.ancestors().skip(1){if parent.join("project.yaml").is_file(){s.package=s.load_package(parent).map(|p|p.dir);break;}}
        s
    }
    fn load_package(&mut self,dir:&Path)->Option<Package>{
        let dir=canonical(dir);if let Some(p)=self.packages.get(&dir){return Some(p.clone());}
        let p=manifest(&dir)?;for file in p.modules.values(){self.owners.insert(file.clone(),dir.clone());}self.packages.insert(dir,p.clone());Some(p)
    }
    fn text(&mut self,file:&Path)->String{
        if let Some(text)=self.texts.get(file){return text.clone();}
        let text=std::fs::read_to_string(file).unwrap_or_default();self.texts.insert(file.to_path_buf(),text.clone());text
    }
    /// The module's tree, parsed once: `fortis_syntax::parse_module` of its text.
    fn tree(&mut self,file:&Path)->Option<std::rc::Rc<fortis_syntax::Parsed>>{
        if let Some(t)=self.trees.get(file){return t.clone();}
        let text=self.text(file);let t=fortis_syntax::parse_module(&text).ok().map(std::rc::Rc::new);self.trees.insert(file.to_path_buf(),t.clone());t
    }
    fn declared(&mut self,file:&Path)->BTreeMap<String,bool>{
        if let Some(d)=self.declared.get(file){return d.clone();}
        let d=match self.tree(file){
            None=>BTreeMap::new(),
            Some(p)=>declarations(N::new(&p.root,&p.toks)).into_iter().filter_map(|d|Some((d.name?,d.exported||(d.kind=="head"&&d.node.direct_tokens().iter().any(|t|t.text=="model"))))).collect(),
        };
        self.declared.insert(file.to_path_buf(),d.clone());d
    }
    fn imported_file(&mut self,file:&Path,segments:&[String])->Option<PathBuf>{
        let path=segments.join(".");
        if let Some(name)=path.strip_prefix("fortis."){
            return [repo().join("reference/library").join(format!("{name}.ft")),repo().join("reference/library/kits").join(format!("{path}.ft"))].into_iter().find(|p|p.is_file()).map(|p|canonical(&p));
        }
        let owner=self.owners.get(file)?;let p=self.packages.get(owner)?.clone();
        let mut names:Vec<_>=std::iter::once(&p.name).chain(p.dependencies.keys()).filter(|name|path==**name||path.starts_with(&format!("{name}."))).cloned().collect();
        names.sort_by_key(String::len);let name=names.last()?;
        let target=if name==&p.name{p.clone()}else{
            let version=p.dependencies.get(name)?;
            // Only the ordinary resolver's graph grants a dependency identity.
            self.packages.values().find(|q|q.name==*name&&q.version==*version).cloned()?

        };
        let suffix=path[name.len()..].trim_start_matches('.');let module=if suffix.is_empty(){target.root.as_deref()?}else{suffix};
        if target.dir!=p.dir&&(!target.exports.contains(module)||module=="tests"||module.starts_with("tests.")){return None;}
        target.modules.get(module).cloned()
    }
    fn bindings(&mut self,file:&Path)->BTreeMap<String,(PathBuf,String)>{
        if let Some(b)=self.bound.get(file){return b.clone();}
        let b=self.bindings_of(file);self.bound.insert(file.to_path_buf(),b.clone());b
    }
    fn bindings_of(&mut self,file:&Path)->BTreeMap<String,(PathBuf,String)>{
        let Some(p)=self.tree(file) else{return BTreeMap::new()};
        let declared=self.declared(file);let mut bindings:BTreeMap<_,_>=declared.keys().map(|n|(n.clone(),(file.to_path_buf(),n.clone()))).collect();
        for imp in imports(N::new(&p.root,&p.toks)){
            let Some(target)=self.imported_file(file,&imp.path)else{continue};
            let exports:BTreeSet<_>=self.declared(&target).into_iter().filter(|(_,v)|*v).map(|(n,_)|n).collect();
            if let Some(members)=imp.members{for name in members{if exports.contains(&name){bindings.entry(name.clone()).or_insert((target.clone(),name));}}}
            else{let alias=imp.alias.unwrap_or_else(||imp.path.last().cloned().unwrap_or_default());if declared.contains_key(&alias){continue;}for name in exports{bindings.entry(format!("{alias}.{name}")).or_insert((target.clone(),name));}}
        }
        bindings
    }
    fn resolve_shape(&mut self,file:&Path,name:&str,seen:&BTreeSet<(PathBuf,String)>)->Option<Scalar>{
        if canonical(file)==canonical(&repo().join("reference/library/prelude.ft")) && super::scalar_base(name){return super::resolve_type(name,&BTreeMap::new(),&mut BTreeSet::new());}
        if canonical(file)==canonical(&repo().join("reference/library/security.ft")) && name=="PasswordHash" {
            return Some(Scalar{base:"PasswordHash".into(),optional:false,nominal:false,variants:vec![],lo:None,hi:None,pg_integer:""});
        }
        let identity=(file.to_path_buf(),name.to_string());if seen.contains(&identity){return None;}if let Some(s)=self.shapes.get(&identity){return Some(s.clone());}
        let text=self.text(file);let p=self.tree(file)?;let mut defs=super::type_defs(N::new(&p.root,&p.toks),&text);
        if !matches!(defs.get(name),Some(TypeDef::Alias(_)|TypeDef::Enum(_,_))){return None;}
        let mut seen=seen.clone();seen.insert(identity.clone());defs.extend(self.imported_definitions(file,&seen));defs.extend(self.imported_constants(file));
        let shape=super::resolve_type(name,&defs,&mut BTreeSet::new())?;self.shapes.insert(identity,shape.clone());Some(shape)
    }
    fn hidden_name(file:&Path,name:&str)->String {
        let hex=shown(file).as_bytes().iter().map(|b|format!("{b:02x}")).collect::<String>();
        format!("!unbound.m{hex}.{name}")
    }
    fn add_definition(&mut self,target:&Path,name:&str,spelling:&str,reverse:&BTreeMap<(PathBuf,String),String>,out:&mut BTreeMap<String,TypeDef>,seen:&mut BTreeSet<(PathBuf,String)>) {
        let identity=(target.to_path_buf(),name.to_string());
        let active=seen.clone();
        if !seen.insert(identity.clone()){return;}
        let shape=self.resolve_shape(target,name,&active);
        if let Some(shape)=shape {
            let text=self.text(target);
            let repr=self.tree(target).and_then(|p|super::type_defs(N::new(&p.root,&p.toks),&text).get(name).cloned()).and_then(|d|match d{TypeDef::Alias(r)=>Some(r),_=>None});
            let repr=repr.map(|r|{
                let compact=r.chars().filter(|c|!c.is_whitespace()).collect::<String>();
                let end=compact.find(['?','<','[']).unwrap_or(compact.len());let base=&compact[..end];
                if let Some((file,nm))=self.bindings(target).get(base).cloned(){
                    let rebound=reverse.get(&(file.clone(),nm.clone())).cloned().unwrap_or_else(||Self::hidden_name(&file,&nm));
                    self.add_definition(&file,&nm,&rebound,reverse,out,seen);
                    rebound+&compact[end..]
                }else{compact}
            });
            out.insert(spelling.into(),TypeDef::Resolved(shape,format!("{}::{name}",shown(target)),repr));
        }else{out.entry(spelling.into()).or_insert(TypeDef::Other);}
        seen.remove(&identity);
    }
    fn imported_definitions(&mut self,file:&Path,seen:&BTreeSet<(PathBuf,String)>)->BTreeMap<String,TypeDef>{
        let bindings=self.bindings(file);let mut reverse=BTreeMap::new();for(spelling,identity)in &bindings{reverse.entry(identity.clone()).or_insert(spelling.clone());}
        let mut out=BTreeMap::new();
        for(spelling,(target,name))in bindings {if target!=file&&!seen.contains(&(target.clone(),name.clone())) {self.add_definition(&target,&name,&spelling,&reverse,&mut out,&mut seen.clone());}}
        out
    }

    fn const_expression(&mut self,target:&Path,name:&str,reverse:&BTreeMap<(PathBuf,String),String>,seen:&BTreeSet<(PathBuf,String)>)->Option<String>{
        let identity=(target.to_path_buf(),name.to_string());if seen.contains(&identity){return None;}
        let text=self.text(target);let parsed=self.tree(target)?;
        let decl=declarations(N::new(&parsed.root,&parsed.toks)).into_iter().find(|d|d.kind=="const"&&d.name.as_deref()==Some(name))?;
        let initial=super::node_text(&text,decl.node.find("constExpr")?);
        let tokens=fortis_syntax::lex(&initial).ok()?;
        let tokens:Vec<_>=tokens.iter().filter(|t|!matches!(t.kind,fortis_syntax::Kind::Nl|fortis_syntax::Kind::Newline|fortis_syntax::Kind::Eof)).collect();
        let scope=self.bindings(target);let mut seen=seen.clone();seen.insert(identity);
        let mut out=String::new();let mut i=0;
        while i<tokens.len(){
            let t=tokens[i];let start=i;i+=1;
            if !matches!(t.kind,fortis_syntax::Kind::Lower|fortis_syntax::Kind::Upper|fortis_syntax::Kind::Kw){out.push_str(&t.text);continue;}
            let mut parts=vec![t.text.clone()];
            while i+1<tokens.len()&&tokens[i].text=="."&&matches!(tokens[i+1].kind,fortis_syntax::Kind::Lower|fortis_syntax::Kind::Upper|fortis_syntax::Kind::Kw){parts.push(tokens[i+1].text.clone());i+=2;}
            let mut replacement=None;
            for end in (1..=parts.len()).rev(){
                let prefix=parts[..end].join(".");let Some((ref_file,ref_name))=scope.get(&prefix)else{continue};
                let ref_parse=self.tree(ref_file)?;
                let is_const=declarations(N::new(&ref_parse.root,&ref_parse.toks)).iter().any(|d|d.name.as_deref()==Some(ref_name)&&d.kind=="const");
                if is_const{
                    let expanded=self.const_expression(ref_file,ref_name,reverse,&seen)?;
                    replacement=Some(if start==0&&i==tokens.len(){expanded}else{format!("({expanded})")});
                }else{
                    let rebound=reverse.get(&(ref_file.clone(),ref_name.clone())).cloned().unwrap_or_else(||Self::hidden_name(ref_file,ref_name));
                    replacement=Some(if end==parts.len(){rebound}else{rebound+"."+&parts[end..].join(".")});
                }
                break;
            }
            if replacement.is_none() && parts.len()==1 && super::scalar_base(&parts[0]) && reverse.values().any(|v|v==&parts[0]) {replacement=Some(format!("!builtin.{}",parts[0]));}
            out.push_str(&replacement.unwrap_or_else(||parts.join(".")));
        }
        Some(out)
    }
    fn imported_constants(&mut self,file:&Path)->BTreeMap<String,TypeDef>{
        let bindings=self.bindings(file);let mut reverse=BTreeMap::new();for(spelling,identity)in &bindings{reverse.entry(identity.clone()).or_insert(spelling.clone());}
        let mut out=BTreeMap::new();for(spelling,(target,name))in bindings{if target!=file{if let Some(v)=self.const_expression(&target,&name,&reverse,&BTreeSet::new()){let target_text=self.text(&target);
                    let annotation=self.tree(&target).and_then(|parsed|{
                        declarations(N::new(&parsed.root,&parsed.toks)).into_iter().find(|d|d.kind=="const"&&d.name.as_deref()==Some(&name)).and_then(|d|d.node.child_node("type")).map(|t|super::node_text(&target_text,t))
                    });
                    let annotation=annotation.map(|a|{
                        let scope=self.bindings(&target);let compact=a.chars().filter(|ch|!ch.is_whitespace()).collect::<String>();
                        let base=compact.trim_end_matches('?');
                        if let Some(identity)=scope.get(base){let rebound=reverse.get(identity).cloned().unwrap_or_else(||Self::hidden_name(&identity.0,&identity.1));rebound+if compact.ends_with('?'){"?"}else{""}}else{compact}
                    });
                    for (inner_file,inner_name) in self.bindings(&target).values().cloned().collect::<Vec<_>>() {
                        let rebound=reverse.get(&(inner_file.clone(),inner_name.clone())).cloned().unwrap_or_else(||Self::hidden_name(&inner_file,&inner_name));
                        self.add_definition(&inner_file,&inner_name,&rebound,&reverse,&mut out,&mut BTreeSet::new());
                    }
                    out.insert(spelling,TypeDef::Constant(v,annotation));}}}out
    }
    fn module_models(&mut self,file:&Path)->BTreeMap<String,Model>{
        if let Some(m)=self.found.get(file){return m.clone();}let text=self.text(file);let mut defs=self.imported_definitions(file,&BTreeSet::new());defs.extend(self.imported_constants(file));let(ms,ps)=super::analyse_with_defs(&text,defs);
        let models=if ps.is_empty(){ms.into_iter().map(|m|(m.name.clone(),m)).collect()}else{BTreeMap::new()};self.found.insert(file.to_path_buf(),models.clone());models
    }
    fn visible_models(&mut self,file:&Path)->(Vec<Model>,BTreeMap<String,(PathBuf,String)>){
        let mut visible=vec![];let mut ids=BTreeMap::new();for(spelling,(target,name))in self.bindings(file){if let Some(mut model)=self.module_models(&target).remove(&name){model.name=spelling.clone();visible.push(model);ids.insert(spelling,(target,name));}}(visible,ids)
    }
}
pub(super) struct Context {pub definitions:BTreeMap<String,TypeDef>,pub visible:Vec<Model>,pub combinations:BTreeMap<String,BTreeSet<Vec<usize>>>}
pub(super) fn package_context(text:&str,file:&Path)->Context{
    let mut s=Sources::new(text,file);let file=s.file.clone();let mut definitions=s.imported_definitions(&file,&BTreeSet::new());definitions.extend(s.imported_constants(&file));let(visible,_)=s.visible_models(&file);
    let mut combinations:BTreeMap<String,BTreeSet<Vec<usize>>>=s.module_models(&file).keys().map(|n|(n.clone(),BTreeSet::new())).collect();
    let mut files=vec![file.clone()];
    if ACTIVE.with(|a|!a.borrow().is_empty()){for package in s.packages.values(){files.extend(package.modules.values().cloned());}}
    else if let Some(package)=s.package.as_ref().and_then(|p|s.packages.get(p)){files.extend(package.modules.values().cloned());}
    files.sort();files.dedup();
    for module in files{let(candidates,ids)=s.visible_models(&module);let text=s.text(&module);let(calls,_)=super::where_calls(&text,&candidates);for c in calls{if let Some((target,name))=ids.get(&c.model){if target==&file{combinations.entry(name.clone()).or_default().insert(c.fields);}}}}
    Context{definitions,visible,combinations}
}

/// Spellings bound to the data kit's Database declaration; nominal newtypes keep their own identity.
pub(crate) fn database_types(text:&str,file:&Path)->BTreeSet<String> {
    let mut sources=Sources::new(text,file);
    let file=sources.file.clone();
    let Some(database)=sources.imported_file(&file,&["fortis".into(),"data".into()]) else { return BTreeSet::new() };
    sources.bindings(&file).into_iter().filter(|(_, identity)| identity == &(database.clone(), "Database".into())).map(|(name, _)| name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The modules of the repository's packages that declare models or read them.
    fn modules() -> Vec<PathBuf> {
        let root = repo();
        let mut out = vec![];
        for dir in ["examples/showcase/v0.5.0-shop", "examples/showcase/v0.4.0-shop", "examples/showcase/v0.3.1-persistent-orders", "examples/showcase/v0.6.0-orders/orders", "conformance/packages/data.authored.models", "conformance/packages/data.key.models", "conformance/packages/data.public.models", "examples/apps/orders"] {
            let mut files = vec![];
            crate::ft_files(&root.join(dir).join("src"), &mut files);
            out.extend(files);
        }
        assert!(out.len() >= 8, "{out:?}");
        out
    }

    fn dump(p: Option<std::rc::Rc<fortis_syntax::Parsed>>) -> Option<String> {
        p.map(|p| {
            let mut s = String::new();
            fortis_syntax::tree::dump(&p.root, &p.toks, &mut s, 0);
            s
        })
    }

    /// D-2241: a file's tree, declarations and bindings, kept per instance, are what a fresh instance computes, for
    /// each module and every module it imports; and a module's context is the same built twice.
    #[test]
    fn kept_readings_equal_fresh_ones() {
        for file in modules() {
            let text = std::fs::read_to_string(&file).unwrap();
            let mut kept = Sources::new(&text, &file);
            let file = kept.file.clone();
            let first = kept.bindings(&file);
            assert_eq!(kept.bindings(&file), first, "{}", file.display());
            let mut targets: Vec<PathBuf> = first.values().map(|(f, _)| f.clone()).collect();
            targets.push(file.clone());
            targets.sort();
            targets.dedup();
            for target in targets {
                let mut fresh = Sources::new(&text, &file);
                assert_eq!(kept.declared(&target), fresh.declared(&target), "{}", target.display());
                assert_eq!(kept.bindings(&target), fresh.bindings_of(&target), "{}", target.display());
                let parsed = fortis_syntax::parse_module(&fresh.text(&target)).ok().map(std::rc::Rc::new);
                assert_eq!(dump(kept.tree(&target)), dump(parsed), "{}", target.display());
            }
            let (one, two) = (package_context(&text, &file), package_context(&text, &file));
            assert_eq!(format!("{:?}", one.definitions), format!("{:?}", two.definitions));
            assert_eq!(format!("{:?}", one.visible), format!("{:?}", two.visible));
            assert_eq!(one.combinations, two.combinations);
        }
    }
}
