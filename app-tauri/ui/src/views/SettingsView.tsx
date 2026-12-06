import SettingsPane from "@/components/SettingsPane";

/** Ajustes: configuración, cifrado, sync y mantenimiento (este último vive dentro). */
export default function SettingsView({ booted }: { booted: boolean }) {
  return <SettingsPane disabled={!booted} />;
}
