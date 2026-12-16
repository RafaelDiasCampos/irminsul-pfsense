<?php
/*
 * Copyright (c) 2026 Irminsul contributors
 * All rights reserved.
 */

require_once("guiconfig.inc");

$pgtitle = array(gettext("Services"), gettext("Irminsul"));
$export_dir = "/var/db/irminsul/exports";
$exports = array();
$unreadable_export = false;

if (is_dir($export_dir)) {
	foreach (glob($export_dir . "/*.json") as $path) {
		$uid = basename($path, ".json");
		if (!preg_match('/^[1-9][0-9]*$/', $uid) || is_link($path) || !is_file($path)) {
			continue;
		}

		$json = file_get_contents($path);
		if ($json === false) {
			$unreadable_export = true;
			continue;
		}
		if (json_decode($json) === null || json_last_error() !== JSON_ERROR_NONE) {
			continue;
		}
		$account_name = "";
		$name_path = $export_dir . "/" . $uid . ".name";
		if (!is_link($name_path) && is_file($name_path) && is_readable($name_path)) {
			$name = file_get_contents($name_path);
			if ($name !== false) {
				$account_name = rtrim($name, "\r\n");
			}
		}

		$exports[] = array(
			"uid" => $uid,
			"account_name" => $account_name,
			"json" => $json,
			"updated" => filemtime($path),
		);
	}
}

usort($exports, function ($left, $right) {
	return $right["updated"] <=> $left["updated"];
});

include("head.inc");
?>
<div class="panel panel-default">
	<div class="panel-heading"><h2 class="panel-title">Genshin Optimizer exports</h2></div>
	<div class="panel-body">
		<p>Irminsul keeps one current GOOD JSON export for each Genshin UID. The service captures game traffic on active Ethernet interfaces.</p>
		<?php if (!is_dir($export_dir) || !is_readable($export_dir) || $unreadable_export): ?>
			<div class="alert alert-danger">The export directory or one of its files is not readable by the WebGUI. Check the Irminsul service and export permissions.</div>
		<?php elseif (count($exports) === 0): ?>
			<div class="alert alert-info">No exports are available yet. Start Genshin traffic through this firewall and enter the game to capture the inventory.</div>
		<?php else: ?>
			<div class="table-responsive">
				<table class="table table-striped table-hover">
					<thead><tr><th>Genshin UID</th><th>Account name</th><th>Last captured</th><th>Action</th></tr></thead>
					<tbody>
					<?php foreach ($exports as $export): ?>
						<tr>
							<td><?=htmlspecialchars($export["uid"], ENT_QUOTES | ENT_SUBSTITUTE, "UTF-8")?></td>
							<td><?=htmlspecialchars($export["account_name"] !== "" ? $export["account_name"] : "—", ENT_QUOTES | ENT_SUBSTITUTE, "UTF-8")?></td>
							<td><?=htmlspecialchars(date("Y-m-d H:i:s", $export["updated"]), ENT_QUOTES | ENT_SUBSTITUTE, "UTF-8")?></td>
							<td><button type="button" class="btn btn-primary btn-sm copy-json" data-json="<?=htmlspecialchars($export["json"], ENT_QUOTES | ENT_SUBSTITUTE, "UTF-8")?>">Copy JSON</button></td>
						</tr>
					<?php endforeach; ?>
					</tbody>
				</table>
			</div>
			<div id="copy-status" role="status" aria-live="polite"></div>
		<?php endif; ?>
	</div>
</div>
<script>
document.querySelectorAll(".copy-json").forEach(function (button) {
	button.addEventListener("click", async function () {
		var json = button.getAttribute("data-json");
		var status = document.getElementById("copy-status");
		try {
			if (navigator.clipboard && window.isSecureContext) {
				await navigator.clipboard.writeText(json);
			} else {
				var field = document.createElement("textarea");
				field.value = json;
				field.setAttribute("readonly", "");
				field.style.position = "fixed";
				field.style.opacity = "0";
				document.body.appendChild(field);
				field.select();
				var copied = document.execCommand("copy");
				field.remove();
				if (!copied) {
					throw new Error("Clipboard access was denied");
				}
			}
			status.textContent = "Copied the latest JSON for UID " + button.closest("tr").cells[0].textContent + ".";
		} catch (error) {
			status.textContent = "Could not copy the JSON. Check clipboard permissions and try again.";
		}
	});
});
</script>
<?php include("foot.inc"); ?>
