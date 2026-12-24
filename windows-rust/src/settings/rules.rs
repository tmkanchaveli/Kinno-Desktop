//! Reuse a familiar release format, with explicit review before saving.
use super::*;
use kinno_windows::selection::RULE_PRESETS;

impl Settings {
    pub(super) fn rule_editor(&mut self, ui:&mut Ui, area:Rect)->bool {
        let x=area.left();let width=area.width();
        let field=rect(x,area.top(),width,46.);
        let input=edit_line(ui,"choice-search",field,&mut self.draft,"Type a rule or pick a preset",false,false);
        name_field(&input,"Source rule");
        let valid=Key::Rule.validate(&self.draft);
        let error=valid.is_err();
        let action_y=field.bottom()+8.;
        let save=rect(x,action_y,115.,46.);
        let cancel=rect(x+120.,action_y,98.,46.);
        if error{
            ui.painter().rect_filled(save.shrink(2.),11,PANEL);
            ui.painter().text(save.center(),Align2::CENTER_CENTER,"Save rule",medium(15.),DIM);
            describe(ui,save,"Save rule unavailable",false);
        }else if text_button(ui,"apply",save,"Save rule",Tone::Primary)
            ||input.lost_focus()&&ui.input(|i|i.key_pressed(egui::Key::Enter)){return true}
        if text_button(ui,"cancel",cancel,"Cancel",Tone::Neutral){self.back();return false}
        if self.previous_rule.as_ref().is_some_and(|v|v!=&self.draft){
            let w=(width-222.).min(135.);
            if text_button(ui,"restore-rule",rect(area.right()-w,action_y,w,46.),if w<122.{"Restore"}else{"Restore draft"},Tone::Neutral)
                &&let Some(previous)=self.previous_rule.take(){
                self.draft=previous;
                focus::request("choice-search");
            }
        }
        let area=Rect::from_min_max(pos2(x-4.,save.bottom()+4.),area.right_bottom()+vec2(4.,0.));
        vertical(ui,"rule-actions",area,|ui|{
            let active=RULE_PRESETS.iter().position(|(_,p)|*p==self.draft);
            let mut choose=None;
            let hint=match active{
                Some(11)=>"Skip releases marked CAM, HDCAM, TS or telesync.",
                Some(12)=>"Exclude Remux, HDR, Dolby Vision, HEVC and 2160p releases.",
                _ if self.draft.is_empty()=>"Choose a preset to start. Leaving the rule empty lets you pick a source each time.",
                _=>"Matches source names, providers and quality. Capitalization doesn’t matter.",
            };
            note(ui,valid.as_ref().err().map(String::as_str).unwrap_or(hint),if error{ERROR}else{DIM});
            let columns=width>=710.;
            let groups=[("Quality",0..4),("Format & sound",4..10),("Language & filters",10..13)];
            let unit=47.;
            let header=39.;
            let grid=if columns{slot(ui,header+6.*unit)}else{Rect::NOTHING};
            for (column,(label,range)) in groups.into_iter().enumerate(){
                let r=if columns{
                    let step=(grid.width()+17.)/3.;
                    rect(grid.left()+step*column as f32,grid.top(),step-17.,grid.height())
                }else{slot(ui,header+range.len()as f32*unit)};
                let heading=rect(r.left()+12.,r.top(),r.width()-15.,header);
                describe(ui,heading,label,true);
                line(ui.painter(),heading,label,medium(15.),DIM);
                for (j,i) in range.enumerate(){
                    let choice=rect(r.left(),r.top()+header+unit*j as f32,r.width(),unit);
                    if row(ui,&format!("preset-{i}"),choice,RULE_PRESETS[i].0,"",None,Some(active==Some(i))).clicked(){choose=Some(i)}
                }
            }
            if let Some(i)=choose&&active!=Some(i){
                if active.is_none()&&!self.draft.is_empty(){self.previous_rule=Some(self.draft.clone())}
                self.draft=RULE_PRESETS[i].1.into();
                focus::request("apply");
            }
        });
        false
    }
}
