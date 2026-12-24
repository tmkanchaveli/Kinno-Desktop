use super::*;
use api::FieldKind;

impl Editor{
    pub(super) fn open(s:&Scraper)->Self{
        let mut values=s.values().clone();
        if !values.is_object(){values=json!({})}
        Self{id:s.id.clone(),before:values.clone(),values,field:None,discard:false,confirm_reset:false}
    }
    pub(super) fn show(&mut self,ui:&mut Ui,store:&mut Store,s:&Scraper)->Result<bool>{
        title(ui,&s.name,"This profile");
        if self.discard||self.confirm_reset{
            note(ui,if self.discard{"Discard these edits?"}else{"Reset the scraper to its defaults? This removes any saved keys."},FG);
            if action(ui,"plugin-keep","Keep editing",Icon::Back,Tone::Neutral){
                self.discard=false;self.confirm_reset=false;focus::request("plugin-save")
            }
            if action(ui,"plugin-confirm",if self.discard{"Discard edits"}else{"Reset settings"},Icon::Close,Tone::Danger){
                if !self.discard{change(store,|d|api::set_shared_values(d,&self.id,&json!({})))?;}
                return Ok(true)
            }
            return Ok(false)
        }
        let fields=s.schema.iter().filter(|f|!matches!(f.kind,FieldKind::Header|FieldKind::Info)).collect::<Vec<_>>();
        if let Some(i)=self.field&&let Some(f)=fields.get(i){
            caption(ui,&f.label);
            for (n,(label,value)) in f.options.iter().enumerate(){
                let r=slot(ui,56.);
                let checked=self.values.get(&f.key).unwrap_or(&f.default)==value;
                if row(ui,&format!("plugin-choice-{n}"),r,label,"",None,Some(checked)).clicked(){
                    self.values[&f.key]=value.clone().into();self.field=None;
                    focus::request(format!("plugin-value-{i}"));
                }
            }
            return Ok(false)
        }
        let mut index=0;
        for f in &s.schema{
            let i=index;
            let key=format!("plugin-value-{i}");
            let val=self.values.get(&f.key).unwrap_or(&f.default);
            match f.kind{
                FieldKind::Info=>{note(ui,&f.label,DIM);continue}
                FieldKind::Header=>{caption(ui,&f.label);continue}
                FieldKind::Toggle=>{
                    let v=val.as_bool().unwrap_or_default();
                    if control(ui,&key,&f.label,&f.description,v){self.values[&f.key]=(!v).into()}
                }
                FieldKind::Text=>{
                    let mut text=val.as_str().unwrap_or_default().to_owned();
                    if field(ui,&key,&f.label,&f.description,&mut text,f.password){focus::request("plugin-save")}
                    if text!=val.as_str().unwrap_or_default(){self.values[&f.key]=text.into();}
                }
                FieldKind::Select=>{
                    let selected=f.options.iter().position(|(_,v)|val==v);
                    let detail=selected.map_or("Choose",|n|f.options[n].0.as_str());
                    let r=slot(ui,64.);
                    if row(ui,&key,r,&f.label,detail,None,None).clicked(){
                        self.field=Some(i);focus::request(format!("plugin-choice-{}",selected.unwrap_or(0)))
                    }
                }
            }
            index+=1;
        }
        ui.add_space(12.);
        if action(ui,"plugin-save","Save settings",Icon::Check,Tone::Primary){
            change(store,|d|api::set_shared_values(d,&self.id,&self.values))?;
            return Ok(true)
        }
        if s.has_saved_settings()&&action(ui,"plugin-restore","Restore previous settings",Icon::Retry,Tone::Neutral){
            change(store,|d|api::restore_values(d.active_mut(),&self.id))?;
            return Ok(true)
        }
        if action(ui,"plugin-reset","Reset settings",Icon::Retry,Tone::Quiet){
            self.confirm_reset=true;focus::request("plugin-keep")
        }
        Ok(false)
    }
}
