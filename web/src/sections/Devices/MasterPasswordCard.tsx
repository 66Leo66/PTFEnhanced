import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { PasswordConfirmField } from "@/components/password-confirm";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";

interface MasterPasswordStatus {
	enabled: boolean;
	configured: boolean;
	max_credential_ttl_secs: number | null;
	web_pin_pairing_enabled: boolean;
}

const TTL_OPTIONS: { label: string; value: string; secs: number | null }[] = [
	{ label: "No Limit (Allow No-Expire)", value: "none", secs: null },
	{ label: "24 Hours", value: "86400", secs: 86_400 },
	{ label: "7 Days", value: "604800", secs: 604_800 },
	{ label: "30 Days", value: "2592000", secs: 2_592_000 },
];

export function MasterPasswordCard({
	onRevokeAll,
	isRevokingAll,
	hasPairedClients,
}: {
	onRevokeAll: () => void;
	isRevokingAll: boolean;
	hasPairedClients: boolean;
}) {
	const qc = useQueryClient();
	const [newMasterPwd, setNewMasterPwd] = useState("");
	const [consolePwd, setConsolePwd] = useState("");
	const [maxTtl, setMaxTtl] = useState<string>("none");
	const [webPinEnabled, setWebPinEnabled] = useState(true);
	const [notice, setNotice] = useState<string | null>(null);

	const statusQuery = useQuery<MasterPasswordStatus>({
		queryKey: ["native-master-password"],
		queryFn: async () => {
			const res = await fetch("/api/v1/native/master-password");
			if (!res.ok) throw new Error(await res.text());
			const data = (await res.json()) as MasterPasswordStatus;
			setMaxTtl(
				data.max_credential_ttl_secs ? String(data.max_credential_ttl_secs) : "none",
			);
			setWebPinEnabled(data.web_pin_pairing_enabled);
			return data;
		},
	});

	const saveMutation = useMutation({
		mutationFn: async () => {
			const chosen = TTL_OPTIONS.find((o) => o.value === maxTtl);
			const res = await fetch("/api/v1/native/master-password", {
				method: "PUT",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					password: consolePwd,
					master_password: newMasterPwd || undefined,
					enabled: newMasterPwd ? true : statusQuery.data?.enabled,
					max_credential_ttl_secs: chosen?.secs ?? undefined,
					clear_max_ttl: chosen?.secs === null,
					web_pin_pairing_enabled: webPinEnabled,
				}),
			});
			if (!res.ok) throw new Error(await res.text());
			return (await res.json()) as MasterPasswordStatus;
		},
		onSuccess: () => {
			setNewMasterPwd("");
			setConsolePwd("");
			setNotice("Master password policy updated (existing paired credentials preserved).");
			qc.invalidateQueries({ queryKey: ["native-master-password"] });
		},
		onError: (err) => {
			setNotice(err instanceof Error ? err.message : String(err));
		},
	});

	const disableMutation = useMutation({
		mutationFn: async () => {
			const res = await fetch("/api/v1/native/master-password", {
				method: "DELETE",
			});
			if (!res.ok) throw new Error(await res.text());
		},
		onSuccess: () => {
			setNotice("Master password pairing disabled.");
			qc.invalidateQueries({ queryKey: ["native-master-password"] });
		},
	});

	const st = statusQuery.data;

	return (
		<Card>
			<CardContent className="space-y-4">
				<div className="flex flex-wrap items-center justify-between gap-2">
					<div>
						<h2 className="text-base font-semibold">
							Client-Side Master Password Pairing (SPAKE2)
						</h2>
						<p className="text-xs text-muted-foreground">
							Allows clients to pair directly over QUIC without opening the web
							panel. Stored as an Argon2id verifier — never plaintext.
						</p>
					</div>
					<span className="rounded bg-muted px-2 py-1 text-xs font-medium">
						{st?.enabled ? "Enabled" : "Disabled"}
					</span>
				</div>

				<div className="grid gap-3 md:grid-cols-2">
					<label className="flex flex-col gap-1 text-sm">
						<span className="font-medium">
							{st?.configured ? "Rotate Master Password" : "Set Master Password"}
						</span>
						<input
							type="password"
							value={newMasterPwd}
							onChange={(e) => setNewMasterPwd(e.target.value)}
							placeholder="Min. 6 characters (leave blank to keep current)"
							className="rounded-md border bg-background px-3 py-2 text-sm"
						/>
					</label>

					<label className="flex flex-col gap-1 text-sm">
						<span className="font-medium">Max Credential TTL Ceiling</span>
						<select
							value={maxTtl}
							onChange={(e) => setMaxTtl(e.target.value)}
							className="rounded-md border bg-background px-3 py-2 text-sm"
						>
							{TTL_OPTIONS.map((o) => (
								<option key={o.value} value={o.value}>
									{o.label}
								</option>
							))}
						</select>
					</label>
				</div>

				<label className="flex items-center gap-2 text-sm">
					<input
						type="checkbox"
						checked={webPinEnabled}
						onChange={(e) => setWebPinEnabled(e.target.checked)}
					/>
					<span>Keep Web PIN pairing enabled as fallback</span>
				</label>

				<PasswordConfirmField
					id="master-password-confirm"
					value={consolePwd}
					onChange={setConsolePwd}
					failure={null}
				/>

				{notice && <p className="text-xs text-muted-foreground">{notice}</p>}

				<div className="flex flex-wrap items-center gap-2">
					<Button
						onClick={() => saveMutation.mutate()}
						disabled={saveMutation.isPending}
					>
						Save Master Password Policy
					</Button>
					{st?.enabled && (
						<Button
							variant="outline"
							onClick={() => disableMutation.mutate()}
							disabled={disableMutation.isPending}
						>
							Disable Master Password
						</Button>
					)}
					{hasPairedClients && (
						<Button
							variant="destructive"
							onClick={onRevokeAll}
							disabled={isRevokingAll}
						>
							Revoke All Credentials
						</Button>
					)}
				</div>
			</CardContent>
		</Card>
	);
}
