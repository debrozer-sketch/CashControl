use std::path::Path;
use std::time::Duration;

use super::*;

#[cfg(not(feature = "public"))]
pub async fn native_find_cashier(
    ip: &str,
    raw_num: &str,
    cash_type: &str,
    data_dir: &Path,
) -> Result<String, String> {
    let tab_num = raw_num.trim();
    if tab_num.is_empty() {
        return Ok("Отменено".into());
    }
    if !tab_num.chars().all(|c| c.is_ascii_digit()) {
        return Err("Табельный номер должен содержать только цифры".into());
    }
    let db_name = if cash_type.eq_ignore_ascii_case("sco3") {
        "sco_v3"
    } else {
        "user"
    };
    let db = crate::db_ops::open_db(None, ip, db_name, data_dir).await?;
    let params: [Option<String>; 1] = [Some(tab_num.to_string())];
    let res = db
        .query_full(
            "SELECT COUNT(*)::bigint AS cnt FROM public.us_user WHERE tab_num = $1::text",
            &params,
        )
        .await
        .map_err(|e| format!("Ошибка запроса к БД ({db_name}): {e}"))?;
    let cnt = res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(crate::db_ops::format_cell)
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    append_app_log(data_dir, "audit", "INFO", &format!("{ip}: поиск кассира {tab_num} -> {cnt}"));
    if cnt > 0 {
        Ok(format!("Кассир с табельным номером {tab_num} найден в БД {db_name} (записей: {cnt})"))
    } else {
        Ok(format!("Кассир с табельным номером {tab_num} не найден в БД {db_name}"))
    }
}

#[cfg(not(feature = "public"))]
pub async fn native_fix_fito(ip: &str, cash_type: &str, data_dir: &Path) -> Result<String, String> {
    if !cash_type.is_empty()
        && !cash_type.eq_ignore_ascii_case("pos")
        && !cash_type.eq_ignore_ascii_case("unknown")
    {
        return Err(format!("Команда только для POS-терминалов (текущий тип: {cash_type})"));
    }
    let session = connect_ssh(ip, data_dir).await?;
    let mut lines = vec!["Остановка кассы (cash stop)...".to_string()];
    if let Err(e) = session.exec("cash stop", Some(Duration::from_secs(20))).await {
        session.disconnect().await;
        return Err(format!("Не удалось остановить кассу: {e}"));
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    lines.push("Касса остановлена".into());

    let xr = match session
        .exec("export DISPLAY=:0 && xrandr", Some(Duration::from_secs(10)))
        .await
    {
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
        Err(e) => {
            session.disconnect().await;
            return Err(format!("{}\nОшибка xrandr: {e}", lines.join("\n")));
        }
    };

    let mut current_output: Option<String> = None;
    let mut best: Option<(u64, String, String, String)> = None;
    for line in xr.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if let Some(idx) = line.find(" connected") {
                current_output = Some(line[..idx].trim().to_string());
            } else {
                current_output = None;
            }
            continue;
        }
        let Some(ref out_name) = current_output else { continue };
        let mut parts = line.split_whitespace();
        let Some(res_str) = parts.next() else { continue };
        let Some((ws, hs)) = res_str.split_once('x') else { continue };
        let (Ok(w), Ok(h)) = (ws.parse::<u64>(), hs.parse::<u64>()) else { continue };
        for rate_raw in parts {
            let clean = rate_raw.trim_end_matches(['*', '+']);
            if let Ok(rate) = clean.parse::<f64>() {
                if rate >= 50.0 {
                    let area = w * h;
                    if best.as_ref().is_none_or(|b| area > b.0) {
                        best = Some((
                            area,
                            res_str.to_string(),
                            format!("{rate:.2}"),
                            out_name.clone(),
                        ));
                    }
                }
                break;
            }
        }
    }

    let Some((_, res, rate, out)) = best else {
        session.disconnect().await;
        return Err(format!(
            "{}\nНе найдено подходящее разрешение (>= 50 Hz)",
            lines.join("\n")
        ));
    };

    lines.push(format!("Монитор: {out}, выбрано: {res} @ {rate} Hz"));
    let apply_cmd = format!("DISPLAY=:0 xrandr --output {out} --mode {res} --rate {rate}");
    let apply_res = session.exec(&apply_cmd, Some(Duration::from_secs(10))).await;
    session.disconnect().await;

    match apply_res {
        Ok(o) if o.exit_code == 0 => {
            append_app_log(
                data_dir,
                "audit",
                "INFO",
                &format!("{ip}: Поправить FITO -> {out} {res}@{rate}"),
            );
            lines.push(format!(
                "Применено разрешение {res} @ {rate} Hz (действует до перезагрузки)."
            ));
            Ok(lines.join("\n"))
        }
        Ok(o) => Err(format!(
            "{}\nОшибка применения: {}",
            lines.join("\n"),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("{}\nОшибка SSH: {e}", lines.join("\n"))),
    }
}

#[cfg(not(feature = "public"))]
pub async fn native_delete_stuck_receipt(
    ip: &str,
    user_input: Option<&str>,
    data_dir: &Path,
) -> Result<String, String> {
    let db = crate::db_ops::open_db(None, ip, "cash", data_dir).await?;
    if let Some(confirm_id_str) = user_input.and_then(|s| s.strip_prefix("CONFIRM_DELETE:")) {
        let id: i64 = confirm_id_str
            .trim()
            .parse()
            .map_err(|_| "Некорректный ID чека".to_string())?;
        let del = db
            .query_full(
                "DELETE FROM public.ch_purchase WHERE id = $1 AND datecommit IS NULL",
                &[Some(id.to_string())],
            )
            .await
            .map_err(|e| format!("Ошибка удаления чека {id}: {e}"))?;
        append_app_log(
            data_dir,
            "audit",
            "INFO",
            &format!("{ip}: удалён зависший чек ID {id}"),
        );
        return Ok(format!(
            "Зависший чек ID {id} удалён (затронуто строк: {}).",
            del.affected
        ));
    }

    let res = db
        .query_full(
            "SELECT * FROM public.ch_purchase ORDER BY id DESC LIMIT 1",
            &[],
        )
        .await
        .map_err(|e| format!("Ошибка чтения ch_purchase: {e}"))?;
    let Some(row) = res.rows.first() else {
        return Ok("Таблица ch_purchase пуста".into());
    };

    let mut id_val = String::new();
    let mut datecommit: Option<String> = None;
    let mut details = Vec::new();
    for (idx, col) in res.columns.iter().enumerate() {
        let val = row.get(idx).and_then(crate::db_ops::format_cell);
        if col == "id" {
            id_val = val.clone().unwrap_or_default();
        }
        if col == "datecommit" {
            datecommit = val.clone();
        }
        details.push(format!(
            "  {col:<28} {}",
            val.as_deref().unwrap_or("-")
        ));
    }

    if let Some(dc) = datecommit {
        return Ok(format!(
            "Зависших чеков не найдено.\nПоследний чек ID {id_val} закрыт: {dc}"
        ));
    }

    Ok(format!(
        "NEED_CONFIRM:{id_val}\nНайден зависший чек ID {id_val}:\n{}",
        details.join("\n")
    ))
}
